//! 极坐标图表：饼图（含环形）与雷达图。
//!
//! 几何照 PlantUML 的 `PieRenderer` / `RadarRenderer`：
//!
//! - 外半径 140、外边距 20、名字间隙（饼 10 / 雷达 8）
//! - 角度从 **12 点** 起、顺时针；`polar(r, a) = (r·sin a, −r·cos a)`
//! - 雷达的环画在 `r-axis` 的刻度上，形状 `circle` 或默认的 `polygon`
//! - 雷达序列填充透明度 64/255，顶点画 6 px 圆点
//! - 缺值画到圆心（与 PlantUML 一致）
//!
//! 弧线一律用**多边形逼近**（每度一个点）：既能直接复用现有 SVG「闭合点序列」的绘制，
//! 也免得在 SVG 里手写 `A` 命令的扫掠标志（大弧/小弧判定最容易出错的地方）。半径 140 时
//! 1° 的弦高约 0.02 px，肉眼与真弧无差。

use crate::theme::{Rgb, Theme};

use super::layout::{wrap_columns, Anchor, ChartLayout, Label, LineSeg, Rect, Shape};
use super::measure::Measurer;
use super::model::{PieSpec, PolarSpec};

/// 外半径（与 PlantUML 一致）
const RADIUS: f32 = 140.0;
/// 画布外边距
const MARGIN: f32 = 20.0;
/// 名字与图的间隙
const PIE_NAME_GAP: f32 = 10.0;
const RADAR_NAME_GAP: f32 = 8.0;
/// 字号
const FONT_SLICE: f32 = 12.0;
const FONT_NAME: f32 = 12.0;
const FONT_TITLE: f32 = 15.0;
const FONT_LEGEND: f32 = 12.0;
/// 行高系数
const LINE_HEIGHT: f32 = 1.45;
/// 雷达顶点标记尺寸
const MARKER_SIZE: f32 = 6.0;
/// 雷达填充透明度（PlantUML 用 64/255）
const RADAR_FILL_ALPHA: f32 = 64.0 / 255.0;
/// 弧线逼近的步长（度）
const ARC_STEP_DEG: f32 = 1.0;
/// 图例行高
const LEGEND_ROW_H: f32 = 20.0;
/// 右侧图例单列最多几行，超出换列
const LEGEND_MAX_ROWS: usize = 10;
/// 图例列间距
const LEGEND_COL_GAP: f32 = 16.0;
const LEGEND_MARKER: f32 = 11.0;

/// 序列默认配色（与笛卡尔图一致）。
const PALETTE: [Rgb; 6] = [
    Rgb(0x4a, 0x90, 0xd9),
    Rgb(0xe0, 0x63, 0x2f),
    Rgb(0x4c, 0xaf, 0x50),
    Rgb(0x9c, 0x6a, 0xde),
    Rgb(0xe6, 0xb4, 0x22),
    Rgb(0x2f, 0xa8, 0xa0),
];

fn palette(index: usize) -> Rgb {
    PALETTE[index % PALETTE.len()]
}

/// 相对亮度（sRGB → 线性，Rec.709 权重），用来决定文字用白字还是黑字。
fn luminance(color: Rgb) -> f32 {
    let channel = |value: u8| {
        let value = value as f32 / 255.0;
        if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(color.0) + 0.7152 * channel(color.1) + 0.0722 * channel(color.2)
}

/// 极坐标上的一个点：角度从 12 点起算，顺时针。
fn polar(radius: f32, angle: f32) -> (f32, f32) {
    (radius * angle.sin(), -radius * angle.cos())
}

/// 一段圆弧上的点（不含起点）。
fn arc_points(radius: f32, from: f32, to: f32) -> Vec<(f32, f32)> {
    let sweep = (to - from).max(0.0);
    let steps = ((sweep.to_degrees() / ARC_STEP_DEG).ceil() as usize).max(1);
    (0..=steps)
        .map(|step| polar(radius, from + sweep * step as f32 / steps as f32))
        .collect()
}

/// 环形的一段：外弧正向 + 内弧反向。
fn ring_sector(outer: f32, inner: f32, from: f32, to: f32) -> Vec<(f32, f32)> {
    let mut points = arc_points(outer, from, to);
    if inner > 0.5 {
        let mut back = arc_points(inner, from, to);
        back.reverse();
        points.extend(back);
    } else {
        points.push((0.0, 0.0));
    }
    points
}

/// 文字宽度/高度（行高按字号 × 1.45）。
fn text_size(measurer: &Measurer, text: &str, size: f32) -> (f32, f32) {
    (measurer.width(text, size), size * LINE_HEIGHT)
}

/// 饼图：`pie.slices` → 布局。
pub fn compute_pie(
    spec: &super::model::Spec,
    pie: &PieSpec,
    theme: &Theme,
    measurer: &Measurer,
) -> Result<ChartLayout, String> {
    let slices: Vec<(String, f64, Rgb)> = pie
        .slices
        .iter()
        .enumerate()
        .filter(|(_, slice)| slice.value > 0.0)
        .map(|(index, slice)| {
            (
                slice.label.clone(),
                slice.value,
                slice.color.unwrap_or_else(|| palette(index)),
            )
        })
        .collect();
    if slices.is_empty() {
        return Err("饼图至少要有一个大于 0 的扇区".to_string());
    }
    let total: f64 = slices.iter().map(|(_, value, _)| *value).sum();

    // 与 PlantUML 同口径：默认把名字写在圈外，**只有写了 legend 语句**才收进图例
    let legend_items: Vec<(String, Rgb)> = if spec.legend.is_some() {
        slices
            .iter()
            .filter(|(label, _, _)| !label.trim().is_empty())
            .map(|(label, _, color)| (label.clone(), *color))
            .collect()
    } else {
        Vec::new()
    };
    let legend_columns = wrap_columns(legend_items.len(), LEGEND_MAX_ROWS);
    let legend_column_widths: Vec<f32> = legend_columns
        .iter()
        .map(|column| {
            column
                .iter()
                .map(|index| {
                    measurer.width(&legend_items[*index].0, FONT_LEGEND) + LEGEND_MARKER + 8.0
                })
                .fold(0.0_f32, f32::max)
        })
        .collect();
    let legend_w = legend_column_widths.iter().sum::<f32>()
        + LEGEND_COL_GAP * (legend_column_widths.len().saturating_sub(1) as f32);

    // 外圈名字占的位置：先量再算画布
    let name_outside = legend_items.is_empty();
    let mut half_w = RADIUS + PIE_NAME_GAP;
    let mut half_h = RADIUS + PIE_NAME_GAP;
    let mut offsets: Vec<(f32, f32, f32, f32)> = Vec::new(); // 每片名字的框（相对圆心）
    let mut angle = 0.0_f32;
    for (label, value, _) in &slices {
        let sweep = 2.0 * std::f32::consts::PI * (*value as f32) / total as f32;
        if name_outside && !label.trim().is_empty() {
            let middle = angle + sweep * 0.5;
            let (width, height) = text_size(measurer, label, FONT_NAME);
            let (ax, ay) = polar(RADIUS + PIE_NAME_GAP, middle);
            // 与 PlantUML `outside()` 同一口径：按方向决定文字框往哪边排
            let left = ax - width * 0.5 * (1.0 - middle.sin());
            let top = ay - height * 0.5 * (1.0 + middle.cos());
            half_w = half_w.max(left.abs() + width);
            half_h = half_h.max(top.abs() + height);
            offsets.push((left, top, width, height));
        }
        angle += sweep;
    }

    let title_text = if spec.title.trim().is_empty() {
        pie.name.trim().to_string()
    } else {
        spec.title.trim().to_string()
    };
    let title_h = if title_text.is_empty() {
        0.0
    } else {
        FONT_TITLE * LINE_HEIGHT + 8.0
    };
    let legend_h = if legend_items.is_empty() {
        0.0
    } else {
        LEGEND_ROW_H * legend_items.len() as f32
    };
    let content_w = half_w * 2.0;
    let content_h = half_h * 2.0;
    let width = content_w.max(160.0) + MARGIN * 2.0 + if legend_w > 0.0 { legend_w + 16.0 } else { 0.0 };
    let height = content_h.max(160.0).max(legend_h) + MARGIN * 2.0 + title_h;

    let cx = MARGIN + half_w;
    let cy = MARGIN + title_h + half_h;

    let mut layout = ChartLayout {
        width,
        height,
        plot: Rect {
            x: cx - RADIUS,
            y: cy - RADIUS,
            w: RADIUS * 2.0,
            h: RADIUS * 2.0,
        },
        ..Default::default()
    };

    // 标题
    if !title_text.is_empty() {
        layout.title = Some(Label {
            text: title_text,
            x: width * 0.5,
            y: MARGIN + FONT_TITLE,
            size: FONT_TITLE,
            anchor: Anchor::Middle,
            rotate: false,
            color: theme.heading,
        });
    }

    // 扇区
    let hole = pie.donut.unwrap_or(0.0);
    let inner = RADIUS * hole.clamp(0.0, 0.95);
    let mut start = 0.0_f32;
    for (index, (_, value, color)) in slices.iter().enumerate() {
        let sweep = 2.0 * std::f32::consts::PI * (*value as f32) / total as f32;
        let end = start + sweep;
        let mut points = ring_sector(RADIUS, inner, start, end);
        for point in &mut points {
            point.0 += cx;
            point.1 += cy;
        }
        layout.shapes.push(Shape {
            points,
            fill: Some(*color),
            fill_opacity: 1.0,
            stroke: None,
            stroke_width: 0.0,
        });

        // 扇区里的数值/占比：写在中间角度、0.62 半径处
        let middle = start + sweep * 0.5;
        let mut texts: Vec<String> = Vec::new();
        if pie.show_labels {
            texts.push(format_value(*value));
        }
        if pie.show_percent {
            texts.push(format_percent(100.0 * *value / total));
        }
        if !texts.is_empty() {
            let text = texts.join(" / ");
            // 浅色扇区上白字看不见：按底色亮度挑黑字
            let ink = if luminance(*color) > 0.62 {
                Rgb(0x22, 0x2a, 0x30)
            } else {
                Rgb(0xff, 0xff, 0xff)
            };
            let ring_radius = if inner > 0.5 {
                inner + (RADIUS - inner) * 0.55
            } else {
                RADIUS * 0.62
            };
            let (ax, ay) = polar(ring_radius, middle);
            layout.texts.push(Label {
                text,
                x: cx + ax,
                y: cy + ay + FONT_SLICE * 0.35,
                size: FONT_SLICE,
                anchor: Anchor::Middle,
                rotate: false,
                color: ink,
            });
        }
        let _ = index;
        start = end;
    }

    // 绕圈的名字
    if name_outside {
        let mut offset_index = 0;
        for (label, _, _) in &slices {
            if label.trim().is_empty() {
                continue;
            }
            let Some((left, top, _, _)) = offsets.get(offset_index).copied() else {
                break;
            };
            offset_index += 1;
            layout.texts.push(Label {
                text: label.clone(),
                x: cx + left,
                y: cy + top + FONT_NAME * 0.95,
                size: FONT_NAME,
                anchor: Anchor::Start,
                rotate: false,
                color: theme.text,
            });
        }
    }

    // 图例（右侧竖排，多了就换列）
    if !legend_items.is_empty() {
        let mut column_x = width - MARGIN - legend_w;
        let top = MARGIN + title_h;
        for (column, indexes) in legend_columns.iter().enumerate() {
            for (row, index) in indexes.iter().enumerate() {
                let (label, color) = &legend_items[*index];
                let y = top + row as f32 * LEGEND_ROW_H;
                layout.legend.push(super::layout::LegendItem {
                    kind: super::model::SeriesKind::Bar,
                    color: *color,
                    label: Label {
                        text: label.clone(),
                        x: column_x + LEGEND_MARKER + 6.0,
                        y: y + FONT_LEGEND,
                        size: FONT_LEGEND,
                        anchor: Anchor::Start,
                        rotate: false,
                        color: theme.text,
                    },
                    marker: Rect {
                        x: column_x,
                        y: y + 2.0,
                        w: LEGEND_MARKER,
                        h: LEGEND_MARKER * 0.8,
                    },
                });
            }
            column_x += legend_column_widths[column] + LEGEND_COL_GAP;
        }
    }

    Ok(layout)
}

/// 雷达图。
pub fn compute_radar(
    spec: &super::model::Spec,
    polar_spec: &PolarSpec,
    theme: &Theme,
    measurer: &Measurer,
) -> Result<ChartLayout, String> {
    let count = polar_spec
        .categories
        .len()
        .max(polar_spec.radar.iter().map(|s| s.values.len()).max().unwrap_or(0));
    if count < 3 {
        return Err("雷达图至少需要 3 个类目".to_string());
    }
    let categories: Vec<String> = (0..count)
        .map(|index| {
            polar_spec
                .categories
                .get(index)
                .cloned()
                .unwrap_or_else(|| format!("{}", index + 1))
        })
        .collect();

    // 径向范围：显式 `r-axis 0 --> N` 优先，否则按数据推
    let (min, max) = match polar_spec.radial.range {
        Some((min, max)) if max > min => (min, max),
        _ => {
            let max_value = polar_spec
                .radar
                .iter()
                .flat_map(|series| series.values.iter())
                .filter_map(|value| *value)
                .fold(0.0_f64, f64::max);
            (0.0, if max_value > 0.0 { max_value } else { 1.0 })
        }
    };
    let ticks: Vec<f64> = match polar_spec.radial.spacing {
        Some(spacing) if spacing > 0.0 => super::ticks::ticks_with_spacing(min, max, spacing),
        _ => super::ticks::ticks(min, max, 5.0),
    };

    let angle_of = |index: usize| 2.0 * std::f32::consts::PI * index as f32 / count as f32;
    let radius_of = |value: f64| -> f32 {
        let range = max - min;
        if range <= 0.0 {
            return 0.0;
        }
        RADIUS * (((value - min) / range).clamp(0.0, 1.0) as f32)
    };

    // 类目名占的位置
    let mut half_w = RADIUS + RADAR_NAME_GAP;
    let mut half_h = RADIUS + RADAR_NAME_GAP;
    let mut name_boxes: Vec<(f32, f32, f32, f32)> = Vec::new();
    for (index, name) in categories.iter().enumerate() {
        let angle = angle_of(index);
        let (width, height) = text_size(measurer, name, FONT_NAME);
        let (ax, ay) = polar(RADIUS + RADAR_NAME_GAP, angle);
        let left = ax - width * 0.5 * (1.0 - angle.sin());
        let top = ay - height * 0.5 * (1.0 + angle.cos());
        half_w = half_w.max(left.abs() + width);
        half_h = half_h.max(top.abs() + height);
        name_boxes.push((left, top, width, height));
    }

    // 雷达图默认给图例：多边形不写名字就分不清谁是谁（这点与饼图相反——
    // 饼图的扇区有自己的名字绕在圈外，PlantUML 默认也是绕圈而不出图例）
    let legend_items: Vec<(String, Rgb)> = polar_spec
        .radar
        .iter()
        .enumerate()
        .filter(|(_, series)| !series.name.trim().is_empty())
        .map(|(index, series)| {
            (
                series.name.clone(),
                series.color.unwrap_or_else(|| palette(index)),
            )
        })
        .collect();
    let legend_columns = wrap_columns(legend_items.len(), LEGEND_MAX_ROWS);
    let legend_column_widths: Vec<f32> = legend_columns
        .iter()
        .map(|column| {
            column
                .iter()
                .map(|index| {
                    measurer.width(&legend_items[*index].0, FONT_LEGEND) + LEGEND_MARKER + 8.0
                })
                .fold(0.0_f32, f32::max)
        })
        .collect();
    let legend_w = legend_column_widths.iter().sum::<f32>()
        + LEGEND_COL_GAP * (legend_column_widths.len().saturating_sub(1) as f32);
    let title_h = if spec.title.trim().is_empty() {
        0.0
    } else {
        FONT_TITLE * LINE_HEIGHT + 8.0
    };
    let width = half_w * 2.0 + MARGIN * 2.0 + if legend_w > 0.0 { legend_w + 16.0 } else { 0.0 };
    let height = half_h * 2.0 + MARGIN * 2.0 + title_h;
    let cx = MARGIN + half_w;
    let cy = MARGIN + title_h + half_h;

    let mut layout = ChartLayout {
        width,
        height,
        plot: Rect {
            x: cx - RADIUS,
            y: cy - RADIUS,
            w: RADIUS * 2.0,
            h: RADIUS * 2.0,
        },
        ..Default::default()
    };

    if !spec.title.trim().is_empty() {
        layout.title = Some(Label {
            text: spec.title.trim().to_string(),
            x: width * 0.5,
            y: MARGIN + FONT_TITLE,
            size: FONT_TITLE,
            anchor: Anchor::Middle,
            rotate: false,
            color: theme.heading,
        });
    }

    // 网格环：画在刻度上，形状按 `circle` / 默认 `polygon`
    for tick in &ticks {
        let ratio = ((*tick - min) / (max - min)) as f32;
        if ratio <= 0.0 {
            continue;
        }
        let radius = RADIUS * ratio.clamp(0.0, 1.0);
        let mut points: Vec<(f32, f32)> = if polar_spec.circle_grid {
            arc_points(radius, 0.0, 2.0 * std::f32::consts::PI)
        } else {
            (0..count).map(|index| polar(radius, angle_of(index))).collect()
        };
        for point in &mut points {
            point.0 += cx;
            point.1 += cy;
        }
        layout.shapes.push(Shape {
            points,
            fill: None,
            fill_opacity: 0.0,
            stroke: Some(theme.rule),
            stroke_width: 1.0,
        });
        // 刻度值：写在第一根辐条**左侧**（右对齐）——右侧留给顶点数值标签，
        // 两者都放右边会在第一个类目处叠字
        layout.texts.push(Label {
            text: super::ticks::format_tick(*tick),
            x: cx - 4.0,
            y: cy - radius + 4.0,
            size: FONT_NAME * 0.9,
            anchor: Anchor::End,
            rotate: false,
            color: theme.muted,
        });
    }

    // 辐条 + 类目名
    for (index, name) in categories.iter().enumerate() {
        let angle = angle_of(index);
        let (ex, ey) = polar(RADIUS, angle);
        layout.grid.push(LineSeg {
            x1: cx,
            y1: cy,
            x2: cx + ex,
            y2: cy + ey,
        });
        if let Some((left, top, _, _)) = name_boxes.get(index).copied() {
            layout.texts.push(Label {
                text: name.clone(),
                x: cx + left,
                y: cy + top + FONT_NAME * 0.95,
                size: FONT_NAME,
                anchor: Anchor::Start,
                rotate: false,
                color: theme.text,
            });
        }
    }

    // 序列：多边形 + 顶点圆点（+ 数值标签）
    for (index, series) in polar_spec.radar.iter().enumerate() {
        let color = series.color.unwrap_or_else(|| palette(index));
        let points: Vec<(f32, f32)> = (0..count)
            .map(|slot| {
                let value = series.values.get(slot).copied().flatten();
                let radius = value.map(radius_of).unwrap_or(0.0);
                let (ax, ay) = polar(radius, angle_of(slot));
                (cx + ax, cy + ay)
            })
            .collect();
        layout.shapes.push(Shape {
            points: points.clone(),
            fill: Some(color),
            fill_opacity: RADAR_FILL_ALPHA,
            stroke: Some(color),
            stroke_width: 2.0,
        });
        for (slot, (x, y)) in points.iter().enumerate() {
            let value = series.values.get(slot).copied().flatten();
            let Some(value) = value else { continue };
            layout.markers.push(super::layout::MarkerPoint {
                x: *x,
                y: *y,
                shape: super::model::Marker::Circle,
                color,
                size: MARKER_SIZE,
            });
            if series.show_labels {
                layout.texts.push(Label {
                    text: format_value(value),
                    x: x + 6.0,
                    y: y - 4.0,
                    size: FONT_NAME * 0.9,
                    anchor: Anchor::Start,
                    rotate: false,
                    color: theme.text,
                });
            }
        }
    }

    // 图例（右侧竖排，多了就换列）
    if !legend_items.is_empty() {
        let mut column_x = width - MARGIN - legend_w;
        let top = MARGIN + title_h;
        for (column, indexes) in legend_columns.iter().enumerate() {
            for (row, index) in indexes.iter().enumerate() {
                let (label, color) = &legend_items[*index];
                let y = top + row as f32 * LEGEND_ROW_H;
                layout.legend.push(super::layout::LegendItem {
                    kind: super::model::SeriesKind::Bar,
                    color: *color,
                    label: Label {
                        text: label.clone(),
                        x: column_x + LEGEND_MARKER + 6.0,
                        y: y + FONT_LEGEND,
                        size: FONT_LEGEND,
                        anchor: Anchor::Start,
                        rotate: false,
                        color: theme.text,
                    },
                    marker: Rect {
                        x: column_x,
                        y: y + 2.0,
                        w: LEGEND_MARKER,
                        h: LEGEND_MARKER * 0.8,
                    },
                });
            }
            column_x += legend_column_widths[column] + LEGEND_COL_GAP;
        }
    }

    Ok(layout)
}

/// 数值转文字（与 `ticks::format_tick` 同口径，避免 3 显示成 3.0）。
fn format_value(value: f64) -> String {
    super::ticks::format_tick(value)
}

/// 占比文字：最多一位小数，`.0` 省掉（PlantUML `formatPercent` 同口径）。
fn format_percent(percent: f64) -> String {
    let text = format!("{percent:.1}");
    if let Some(head) = text.strip_suffix(".0") {
        format!("{head}%")
    } else {
        format!("{text}%")
    }
}
