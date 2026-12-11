//! 布局：先把所有文字量出来，再按「标题 → 图例 → 轴 → 绘图区」的顺序分配空间，
//! 最后把数据点换算成像素坐标。
//!
//! 顺序与 Mermaid 的 `layout/layout.ts` 一致（它顶部注释写的就是这个分配次序），只是这里
//! 没有 DOM 与 d3，长度全部来自常量表 + 真实文本测量。
//!
//! 横向图表（`orientation horizontal`）不是把竖向图转 90°——文字跟着转会变成竖排。这里的
//! 做法是把「类目轴 / 值轴」抽象成两个方向：类目轴在竖向图里走横、横向图里走竖；值轴反之。
//! 所有元素都通过 `cat_pos` 与 `val_pos` 落位，两个方向共用同一套几何。

use crate::theme::{Rgb, Theme};

use super::measure::Measurer;
use super::model::{LegendPos, Marker, Orientation, SeriesKind, Spec, StackMode, XAxis};
use super::scale;
use super::ticks;

// ── 尺寸常量（与 Mermaid `layout/metrics.ts` 的角色相同：长度只在这里出现）─────────

/// 画布外边距
const PAD: f32 = 16.0;
/// 刻度线长度
const TICK_LEN: f32 = 5.0;
/// 标签与轴、标签与绘图区的间隙
const LABEL_GAP: f32 = 6.0;
/// 刻度标签字号
const FONT_TICK: f32 = 12.0;
/// 标题字号
const FONT_TITLE: f32 = 15.0;
/// 图例字号
const FONT_LEGEND: f32 = 12.0;
/// 轴标题字号
const FONT_AXIS: f32 = 12.0;
/// 行高系数
const LINE_HEIGHT: f32 = 1.45;
/// 默认画布宽度（窄了会被预览按可用宽度等比缩小）
const DEFAULT_WIDTH: f32 = 720.0;
/// 最小绘图区宽度
const MIN_PLOT_WIDTH: f32 = 260.0;
/// y 轴目标刻度段数
const Y_TICK_COUNT: f64 = 6.0;
/// x 轴目标刻度段数
const X_TICK_COUNT: f64 = 6.0;
/// 柱子占槽宽的比例
const BAR_FILL_RATIO: f32 = 0.72;
/// 散点标记尺寸
pub const MARKER_SIZE: f32 = 6.0;
/// 面积图填充不透明度
pub const AREA_OPACITY: f32 = 0.72;
/// 图例标记尺寸
const LEGEND_MARKER_W: f32 = 14.0;
const LEGEND_MARKER_H: f32 = 10.0;
/// 图例行高
const LEGEND_ROW_H: f32 = 20.0;
/// 右侧图例单列最多几行，超出就再开一列（否则序列一多就顶出画布）
const LEGEND_MAX_ROWS: usize = 10;
/// 图例列间距
const LEGEND_COL_GAP: f32 = 16.0;
/// 底部图例里一项占的额外宽度（标记与文字之间的空档 + 项间距）
const LEGEND_ITEM_GAP: f32 = 16.0;

/// 序列默认配色（未在语法里指定 `#rrggbb` 时按顺序取）。
const PALETTE: [Rgb; 6] = [
    Rgb(0x4a, 0x90, 0xd9),
    Rgb(0xe0, 0x63, 0x2f),
    Rgb(0x4c, 0xaf, 0x50),
    Rgb(0x9c, 0x6a, 0xde),
    Rgb(0xe6, 0xb4, 0x22),
    Rgb(0x2f, 0xa8, 0xa0),
];

/// 文本水平锚点。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    Start,
    Middle,
    End,
}

/// 一段要画的文字（`y` 是基线）。
#[derive(Clone, Debug)]
pub struct Label {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub anchor: Anchor,
    /// 逆时针旋转 90°（竖排轴标题用）
    pub rotate: bool,
    pub color: Rgb,
}

/// 一条线段。
#[derive(Clone, Copy, Debug, Default)]
pub struct LineSeg {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
}

impl LineSeg {
    fn new(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self { x1, y1, x2, y2 }
    }
}

/// 一个刻度：位置（沿所属轴）+ 标签。
#[derive(Clone, Debug)]
pub struct Tick {
    pub at: f32,
    pub label: Label,
    /// 刻度短线
    pub mark: LineSeg,
}

/// 矩形。
#[derive(Clone, Copy, Debug, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
}

/// 一根柱子。
#[derive(Clone, Debug)]
pub struct Bar {
    pub rect: Rect,
    pub color: Rgb,
}

/// 一条折线。
#[derive(Clone, Debug)]
pub struct Polyline {
    pub points: Vec<(f32, f32)>,
    pub color: Rgb,
}

/// 一块面积填充（多边形）。
#[derive(Clone, Debug)]
pub struct Area {
    pub points: Vec<(f32, f32)>,
    pub color: Rgb,
}

/// 一个散点标记。
#[derive(Clone, Debug)]
pub struct MarkerPoint {
    pub x: f32,
    pub y: f32,
    pub shape: Marker,
    pub color: Rgb,
    pub size: f32,
}

/// 一条标注：文字 +（可选）指向数据点的箭头。
#[derive(Clone, Debug)]
pub struct AnnotationMark {
    pub label: Label,
    pub arrow: Option<LineSeg>,
}

/// 图例项。
#[derive(Clone, Debug)]
pub struct LegendItem {
    pub marker: Rect,
    pub kind: SeriesKind,
    pub label: Label,
    pub color: Rgb,
}

/// 布局结果：paint 只需要照着画。
#[derive(Clone, Debug, Default)]
pub struct ChartLayout {
    pub width: f32,
    pub height: f32,
    pub plot: Rect,
    /// 主值轴轴线（竖向图：左侧竖线；横向图：底部横线）
    pub value_axis: LineSeg,
    /// 副值轴轴线（没用副轴时为全零）
    pub value2_axis: Option<LineSeg>,
    /// 类目轴轴线（穿零值那条，零不在范围内就贴边）
    pub cat_axis: LineSeg,
    pub grid: Vec<LineSeg>,
    pub title: Option<Label>,
    pub value_title: Option<Label>,
    pub cat_title: Option<Label>,
    pub value2_title: Option<Label>,
    pub value_ticks: Vec<Tick>,
    pub value2_ticks: Vec<Tick>,
    pub cat_ticks: Vec<Tick>,
    pub bars: Vec<Bar>,
    pub lines: Vec<Polyline>,
    pub areas: Vec<Area>,
    pub markers: Vec<MarkerPoint>,
    pub annotations: Vec<AnnotationMark>,
    pub legend: Vec<LegendItem>,
    /// 极坐标图（饼图/雷达图）的填充形状：扇区、环、雷达多边形
    pub shapes: Vec<Shape>,
    /// 自由摆放的文字（扇区标签、雷达顶点值、数据点标签）
    pub texts: Vec<Label>,
}

/// 一个填充形状：闭合点序列 + 填充/描边。
#[derive(Clone, Debug, Default)]
pub struct Shape {
    pub points: Vec<(f32, f32)>,
    pub fill: Option<crate::theme::Rgb>,
    pub fill_opacity: f32,
    pub stroke: Option<crate::theme::Rgb>,
    pub stroke_width: f32,
}

impl ChartLayout {
    /// 供测试与调试：主值轴刻度位置。
    pub fn value_tick_positions(&self) -> Vec<f32> {
        self.value_ticks.iter().map(|tick| tick.at).collect()
    }
}

/// x 轴解析后的形态。
enum ResolvedX {
    /// 类目轴（含「由数据推断」的情形：类目是 1…n）
    Band(Vec<String>),
    /// 数值轴
    Numeric(f64, f64),
}

/// 一条序列换算到数据空间的点（x：类目轴时是索引，数值轴时是数值）。
#[derive(Clone, Copy)]
struct DataPoint {
    x: f64,
    y: f64,
}

/// 主入口：`Spec` → 布局。
pub fn compute(spec: &Spec, theme: &Theme) -> Result<ChartLayout, String> {
    let measurer = Measurer::new(crate::diagram::font_db().clone());
    let horizontal = spec.orientation == Orientation::Horizontal;

    // ── 轴定义 ─────────────────────────────────────────────────────────
    let x_resolved = resolve_x(spec);
    let (y_min, y_max) = resolve_domain(&spec.y, spec.series.iter().filter(|s| !s.axis2));
    let y_values = resolve_tick_values(&spec.y, y_min, y_max);
    let secondary = spec.y2.clone().filter(|_| spec.uses_secondary_axis());
    let (y2_min, y2_max, y2_values) = match &secondary {
        Some(axis) => {
            let (min, max) = resolve_domain(axis, spec.series.iter().filter(|s| s.axis2));
            let values = resolve_tick_values(axis, min, max);
            (min, max, values)
        }
        None => (0.0, 1.0, Vec::new()),
    };

    // ── 数据点（数据空间）────────────────────────────────────────────────
    let series_points: Vec<Vec<DataPoint>> = spec
        .series
        .iter()
        .map(|series| data_points(series, &x_resolved))
        .collect();

    // ── 先量文字 ────────────────────────────────────────────────────────
    let value_labels: Vec<(f64, String)> = y_values
        .iter()
        .map(|value| (*value, tick_label(&spec.y, *value)))
        .collect();
    let value_label_width = value_labels
        .iter()
        .map(|(_, text)| measurer.width(text, FONT_TICK))
        .fold(0.0f32, f32::max);

    let value2_labels: Vec<(f64, String)> = y2_values
        .iter()
        .map(|value| {
            let text = secondary
                .as_ref()
                .map(|axis| tick_label(axis, *value))
                .unwrap_or_else(|| ticks::format_tick(*value));
            (*value, text)
        })
        .collect();
    let value2_label_width = value2_labels
        .iter()
        .map(|(_, text)| measurer.width(text, FONT_TICK))
        .fold(0.0f32, f32::max);

    let cat_labels: Vec<(f64, String)> = match &x_resolved {
        ResolvedX::Band(categories) => categories
            .iter()
            .enumerate()
            .map(|(index, name)| (index as f64, name.clone()))
            .collect(),
        ResolvedX::Numeric(min, max) => {
            let values = ticks::ticks(*min, *max, X_TICK_COUNT);
            let values = if values.is_empty() {
                vec![*min, *max]
            } else {
                values
            };
            values
                .into_iter()
                .map(|value| (value, ticks::format_tick(value)))
                .collect()
        }
    };
    let cat_label_width = cat_labels
        .iter()
        .map(|(_, text)| measurer.width(text, FONT_TICK))
        .fold(0.0f32, f32::max);

    // 图例（只有带名字的序列才进图例）
    let legend_pos = spec.legend.unwrap_or(LegendPos::Right);
    let entries: Vec<(SeriesKind, String, Rgb)> = spec
        .series
        .iter()
        .enumerate()
        .filter(|(_, series)| !series.name.trim().is_empty())
        .map(|(index, series)| {
            (
                series.kind,
                series.name.clone(),
                series.color.unwrap_or(PALETTE[index % PALETTE.len()]),
            )
        })
        .collect();
    let entry_widths: Vec<f32> = entries
        .iter()
        .map(|(_, name, _)| LEGEND_MARKER_W + LABEL_GAP + measurer.width(name, FONT_LEGEND))
        .collect();
    let has_legend = !entries.is_empty();
    // 右侧图例：竖排到底就换列（按固定的行数上限，免得「行数取决于绘图区高度、
    // 绘图区宽度又取决于列数」这种死循环）
    let legend_columns: Vec<Vec<usize>> = if has_legend && legend_pos == LegendPos::Right {
        wrap_columns(entries.len(), LEGEND_MAX_ROWS)
    } else {
        Vec::new()
    };
    let legend_column_widths: Vec<f32> = legend_columns
        .iter()
        .map(|column| {
            column
                .iter()
                .map(|index| entry_widths[*index])
                .fold(0.0f32, f32::max)
        })
        .collect();
    let legend_text_width = legend_column_widths.iter().sum::<f32>()
        + LEGEND_COL_GAP * (legend_column_widths.len().saturating_sub(1) as f32);
    // 底部图例：按可用宽度折行（宽度用默认画布估，画布不会随图例变宽）
    let bottom_available = DEFAULT_WIDTH - PAD * 2.0 - 60.0;
    let legend_rows: Vec<Vec<usize>> = if has_legend && legend_pos == LegendPos::Bottom {
        wrap_rows(&entry_widths, bottom_available, LEGEND_ITEM_GAP)
    } else {
        Vec::new()
    };
    let legend_bottom_rows = legend_rows.len().max(1) as f32;

    // ── 分配空间 ────────────────────────────────────────────────────────
    let title_text = spec.title.trim().to_string();
    let value_title_text = spec.y.title.trim().to_string();
    let cat_title_text = x_resolved_title(spec);
    let value2_title_text = secondary
        .as_ref()
        .map(|axis| axis.title.trim().to_string())
        .unwrap_or_default();
    let cat_label_height = FONT_TICK * LINE_HEIGHT;

    // 竖向图：类目轴在底部（要行高）、值轴在左侧（要标签宽度）
    // 横向图：类目轴在左侧（要标签宽度）、值轴在底部（要行高）
    let primary_label_space = if horizontal {
        cat_label_width
    } else {
        value_label_width
    };
    let secondary_label_space = if horizontal {
        value2_label_width
    } else {
        cat_label_width * 0.5
    };
    let secondary_axis_extra = value2_label_width + TICK_LEN + LABEL_GAP
        + if value2_title_text.is_empty() {
            0.0
        } else {
            FONT_AXIS * LINE_HEIGHT
        };

    let mut left = PAD + primary_label_space + TICK_LEN + LABEL_GAP;
    let left_title = if horizontal {
        &cat_title_text
    } else {
        &value_title_text
    };
    if !left_title.is_empty() {
        left += FONT_AXIS * LINE_HEIGHT;
    }
    let legend_right_w = if legend_pos == LegendPos::Right && has_legend {
        legend_text_width + LEGEND_COL_GAP + PAD
    } else {
        0.0
    };
    let right = PAD.max(secondary_label_space + LABEL_GAP)
        + if !horizontal && secondary.is_some() {
            secondary_axis_extra
        } else {
            0.0
        }
        + legend_right_w;

    let bottom_axis_title = if horizontal {
        &value_title_text
    } else {
        &cat_title_text
    };
    let mut bottom = TICK_LEN + 3.0 + cat_label_height + LABEL_GAP * 0.5;
    if !bottom_axis_title.is_empty() {
        bottom += FONT_AXIS * LINE_HEIGHT + 2.0;
    }
    let legend_bottom_h = if legend_pos == LegendPos::Bottom && has_legend {
        LEGEND_ROW_H * legend_bottom_rows + LABEL_GAP
    } else {
        0.0
    };
    bottom += legend_bottom_h;

    let top_secondary_extra = if horizontal && secondary.is_some() {
        cat_label_height + TICK_LEN + LABEL_GAP * 2.0
            + if value2_title_text.is_empty() {
                0.0
            } else {
                FONT_AXIS * LINE_HEIGHT
            }
    } else {
        0.0
    };
    let top = PAD
        + if title_text.is_empty() {
            0.0
        } else {
            FONT_TITLE * LINE_HEIGHT + LABEL_GAP
        }
        + top_secondary_extra;

    let width = DEFAULT_WIDTH.max(left + right + MIN_PLOT_WIDTH);
    let plot_width = (width - left - right).max(MIN_PLOT_WIDTH);
    let plot_height = (plot_width * if horizontal { 0.55 } else { 0.52 }).clamp(160.0, 400.0);
    let plot = Rect {
        x: left,
        y: top,
        w: plot_width,
        h: plot_height,
    };
    let height = top + plot.h + bottom + PAD;

    // ── 数据空间 → 像素 ────────────────────────────────────────────────
    let cat_range = if horizontal {
        (plot.y, plot.bottom())
    } else {
        (plot.x, plot.right())
    };
    let val_range = if horizontal {
        (plot.x, plot.right())
    } else {
        (plot.bottom(), plot.y)
    };

    let cat_slot = match &x_resolved {
        ResolvedX::Band(categories) => scale::band_slot_px(categories.len().max(1), cat_range),
        // 数值轴的刻度是等距分布的：槽位就是「相邻刻度间距」，与数据点数无关
        ResolvedX::Numeric(..) => {
            (cat_range.1 - cat_range.0).abs() / cat_labels.len().max(1) as f32
        }
    };
    // 类目多到标签会挤在一起时，隔几个显示一个（刻度线仍全画，只省掉标签）
    let label_need = if horizontal {
        cat_label_height
    } else {
        cat_label_width + 8.0
    };
    let label_stride = if cat_slot > 0.0 && label_need > cat_slot {
        (label_need / cat_slot).ceil() as usize
    } else {
        1
    };

    let cat_pos = |value: f64| -> f32 {
        match &x_resolved {
            ResolvedX::Band(categories) => {
                let centers = scale::band_centers_inset_px(categories.len(), cat_range);
                let index = value.round().max(0.0) as usize;
                centers
                    .get(index)
                    .copied()
                    .unwrap_or((cat_range.0 + cat_range.1) * 0.5)
            }
            ResolvedX::Numeric(min, max) => scale::linear_px((*min, *max), cat_range)(value),
        }
    };
    let val_pos = scale::linear_px((y_min, y_max), val_range);
    let val2_pos = scale::linear_px((y2_min, y2_max), val_range);
    let clamp_val = |value: f32| -> f32 {
        if horizontal {
            value.clamp(plot.x, plot.right())
        } else {
            value.clamp(plot.y, plot.bottom())
        }
    };
    let zero_pos = clamp_val(val_pos(0.0));

    let point_px = |point: DataPoint, axis2: bool| -> (f32, f32) {
        let value = if axis2 { val2_pos(point.y) } else { val_pos(point.y) };
        if horizontal {
            (value, cat_pos(point.x))
        } else {
            (cat_pos(point.x), value)
        }
    };

    // ── 柱子与面积（含堆叠）──────────────────────────────────────────────
    let bar_indexes: Vec<usize> = spec
        .series
        .iter()
        .enumerate()
        .filter(|(_, series)| series.kind == SeriesKind::Bar)
        .map(|(index, _)| index)
        .collect();
    let area_indexes: Vec<usize> = spec
        .series
        .iter()
        .enumerate()
        .filter(|(_, series)| series.kind == SeriesKind::Area)
        .map(|(index, _)| index)
        .collect();

    let mut bars = Vec::new();
    let mut areas = Vec::new();
    let stacked = spec.stack == StackMode::Stacked;

    // 堆叠：按「点序号」逐层累加（与 PlantUML StackLayout 的口径一致）
    let category_count = series_points
        .iter()
        .map(|points| points.len())
        .max()
        .unwrap_or(0)
        .max(1);
    let mut positive = vec![0.0f64; category_count];
    let mut negative = vec![0.0f64; category_count];

    if !bar_indexes.is_empty() {
        let groups = bar_indexes.len().max(1);
        let group_width = cat_slot * BAR_FILL_RATIO;
        let thickness = if stacked {
            group_width
        } else {
            group_width / groups as f32
        };
        for (group, series_index) in bar_indexes.iter().enumerate() {
            let series = &spec.series[*series_index];
            let color = series.color.unwrap_or(PALETTE[*series_index % PALETTE.len()]);
            for (index, point) in series_points[*series_index].iter().enumerate() {
                let (from, to) = if stacked {
                    let slot = index.min(category_count - 1);
                    let base = if point.y >= 0.0 {
                        positive[slot]
                    } else {
                        negative[slot]
                    };
                    let top = base + point.y;
                    if point.y >= 0.0 {
                        positive[slot] = top;
                    } else {
                        negative[slot] = top;
                    }
                    (base, top)
                } else {
                    (0.0, point.y)
                };
                let a = val_pos(from) as f32;
                let b = val_pos(to) as f32;
                let center = cat_pos(point.x);
                let start = center - group_width * 0.5
                    + if stacked { 0.0 } else { thickness * group as f32 };
                let rect = if horizontal {
                    Rect {
                        x: a.min(b),
                        y: start,
                        w: (a - b).abs(),
                        h: thickness.max(1.0),
                    }
                } else {
                    Rect {
                        x: start,
                        y: a.min(b),
                        w: thickness.max(1.0),
                        h: (a - b).abs(),
                    }
                };
                bars.push(Bar { rect, color });
            }
        }
    }

    // 面积：先重置累加器，再按序列顺序堆叠
    positive.iter_mut().for_each(|value| *value = 0.0);
    negative.iter_mut().for_each(|value| *value = 0.0);
    for series_index in &area_indexes {
        let series = &spec.series[*series_index];
        let color = series.color.unwrap_or(PALETTE[*series_index % PALETTE.len()]);
        let points = &series_points[*series_index];
        if points.is_empty() {
            continue;
        }
        let mut top_line: Vec<(f32, f32)> = Vec::with_capacity(points.len());
        let mut bottom_line: Vec<(f32, f32)> = if stacked {
            Vec::with_capacity(points.len())
        } else {
            Vec::new()
        };
        for (index, point) in points.iter().enumerate() {
            let (from, to) = if stacked {
                let slot = index.min(category_count - 1);
                let base = if point.y >= 0.0 {
                    positive[slot]
                } else {
                    negative[slot]
                };
                let top = base + point.y;
                if point.y >= 0.0 {
                    positive[slot] = top;
                } else {
                    negative[slot] = top;
                }
                (base, top)
            } else {
                (0.0, point.y)
            };
            let (top_x, top_y) = point_px(
                DataPoint {
                    x: point.x,
                    y: to,
                },
                series.axis2,
            );
            top_line.push((top_x, top_y));
            if stacked {
                let (bottom_x, bottom_y) = point_px(
                    DataPoint {
                        x: point.x,
                        y: from,
                    },
                    series.axis2,
                );
                bottom_line.push((bottom_x, bottom_y));
            }
        }
        let polygon: Vec<(f32, f32)> = if stacked {
            // 堆叠：上沿顺势回到底沿（一条带状区域）
            let mut polygon = top_line;
            bottom_line.reverse();
            polygon.extend(bottom_line);
            polygon
        } else {
            // 非堆叠：底边落在零基准线上（一眼看出面积占比）
            let base = if series.axis2 {
                clamp_val(val2_pos(0.0))
            } else {
                zero_pos
            };
            let first = top_line.first().copied().unwrap_or((plot.x, base));
            let last = top_line.last().copied().unwrap_or((plot.right(), base));
            let mut polygon = Vec::with_capacity(top_line.len() + 2);
            if horizontal {
                polygon.push((base, first.1));
                polygon.extend(top_line);
                polygon.push((base, last.1));
            } else {
                polygon.push((first.0, base));
                polygon.extend(top_line);
                polygon.push((last.0, base));
            }
            polygon
        };
        areas.push(Area {
            points: polygon,
            color,
        });
    }

    // ── 折线与散点 ──────────────────────────────────────────────────────
    let mut lines = Vec::new();
    let mut markers = Vec::new();
    for (index, series) in spec.series.iter().enumerate() {
        let color = series.color.unwrap_or(PALETTE[index % PALETTE.len()]);
        match series.kind {
            SeriesKind::Line | SeriesKind::Area => {
                let points: Vec<(f32, f32)> = series_points[index]
                    .iter()
                    .map(|point| point_px(*point, series.axis2))
                    .collect();
                if points.len() == 1 {
                    lines.push(Polyline {
                        points: vec![points[0], points[0]],
                        color,
                    });
                } else if points.len() >= 2 {
                    lines.push(Polyline { points, color });
                }
            }
            SeriesKind::Scatter => {
                for point in &series_points[index] {
                    let (x, y) = point_px(*point, series.axis2);
                    markers.push(MarkerPoint {
                        x,
                        y,
                        shape: series.marker,
                        color,
                        size: MARKER_SIZE,
                    });
                }
            }
            SeriesKind::Bar => {}
        }
    }

    // ── 数据点标签 ──────────────────────────────────────────────────────
    // `bar [1, 2] labels` 写数值；`[5 "peak"]` 写自定义文字（自定义优先）。
    let mut texts: Vec<Label> = Vec::new();
    for (index, series) in spec.series.iter().enumerate() {
        if !series.show_values && series.labels.iter().all(|label| label.is_none()) {
            continue;
        }
        let color = series.color.unwrap_or(PALETTE[index % PALETTE.len()]);
        for (slot, point) in series_points[index].iter().enumerate() {
            let custom = series.labels.get(slot).cloned().flatten();
            let text = match custom {
                Some(label) if !label.trim().is_empty() => label,
                Some(_) => continue,
                None if series.show_values => ticks::format_tick(point.y),
                None => continue,
            };
            let (x, y) = point_px(*point, series.axis2);
            // 柱子的值写在柱顶正中；折线/面积/散点写在点的右上方——
            // 两类都居中会在「柱子刚好托着折线」时叠字
            let (label_x, label_y, anchor) = if horizontal {
                (x + 6.0, y + FONT_TICK * 0.35, Anchor::Start)
            } else if matches!(series.kind, SeriesKind::Bar) {
                (x, y - 6.0, Anchor::Middle)
            } else {
                (x + 5.0, y - 7.0, Anchor::Start)
            };
            texts.push(Label {
                text,
                x: label_x,
                y: label_y,
                size: FONT_TICK,
                anchor,
                rotate: false,
                color,
            });
        }
    }

    // ── 轴线、网格、刻度 ────────────────────────────────────────────────
    let muted_color = theme.muted;
    let text_color = theme.text;
    let value_axis = if horizontal {
        LineSeg::new(plot.x, plot.bottom(), plot.right(), plot.bottom())
    } else {
        LineSeg::new(plot.x, plot.y, plot.x, plot.bottom())
    };
    let value2_axis = secondary.as_ref().map(|_| {
        if horizontal {
            LineSeg::new(plot.x, plot.y, plot.right(), plot.y)
        } else {
            LineSeg::new(plot.right(), plot.y, plot.right(), plot.bottom())
        }
    });
    let cat_axis = if horizontal {
        LineSeg::new(zero_pos, plot.y, zero_pos, plot.bottom())
    } else {
        LineSeg::new(plot.x, zero_pos, plot.right(), zero_pos)
    };

    let value_ticks: Vec<Tick> = value_labels
        .iter()
        .map(|(value, text)| {
            let at = val_pos(*value) as f32;
            if horizontal {
                let baseline = plot.bottom() + TICK_LEN + 3.0 + FONT_TICK * 0.78;
                Tick {
                    at,
                    label: Label {
                        text: text.clone(),
                        x: at,
                        y: baseline,
                        size: FONT_TICK,
                        anchor: Anchor::Middle,
                        rotate: false,
                        color: muted_color,
                    },
                    mark: LineSeg::new(at, plot.bottom(), at, plot.bottom() + TICK_LEN),
                }
            } else {
                Tick {
                    at,
                    label: Label {
                        text: text.clone(),
                        x: plot.x - TICK_LEN - 3.0,
                        y: at + FONT_TICK * 0.36,
                        size: FONT_TICK,
                        anchor: Anchor::End,
                        rotate: false,
                        color: muted_color,
                    },
                    mark: LineSeg::new(plot.x - TICK_LEN, at, plot.x, at),
                }
            }
        })
        .collect();

    let value2_ticks: Vec<Tick> = value2_labels
        .iter()
        .map(|(value, text)| {
            let at = val2_pos(*value) as f32;
            if horizontal {
                Tick {
                    at,
                    label: Label {
                        text: text.clone(),
                        x: at,
                        y: plot.y - TICK_LEN - 3.0,
                        size: FONT_TICK,
                        anchor: Anchor::Middle,
                        rotate: false,
                        color: muted_color,
                    },
                    mark: LineSeg::new(at, plot.y - TICK_LEN, at, plot.y),
                }
            } else {
                Tick {
                    at,
                    label: Label {
                        text: text.clone(),
                        x: plot.right() + TICK_LEN + 3.0,
                        y: at + FONT_TICK * 0.36,
                        size: FONT_TICK,
                        anchor: Anchor::Start,
                        rotate: false,
                        color: muted_color,
                    },
                    mark: LineSeg::new(plot.right(), at, plot.right() + TICK_LEN, at),
                }
            }
        })
        .collect();

    let cat_label_offset = if horizontal {
        plot.x - TICK_LEN - 3.0
    } else {
        plot.bottom() + TICK_LEN + 3.0 + FONT_TICK * 0.78
    };
    let cat_ticks: Vec<Tick> = cat_labels
        .iter()
        .enumerate()
        .map(|(index, (value, text))| {
            let at = cat_pos(*value);
            let text = if label_stride > 1 && index % label_stride != 0 {
                String::new()
            } else {
                text.clone()
            };
            if horizontal {
                Tick {
                    at,
                    label: Label {
                        text,
                        x: cat_label_offset,
                        y: at + FONT_TICK * 0.36,
                        size: FONT_TICK,
                        anchor: Anchor::End,
                        rotate: false,
                        color: muted_color,
                    },
                    mark: LineSeg::new(plot.x - TICK_LEN, at, plot.x, at),
                }
            } else {
                Tick {
                    at,
                    label: Label {
                        text,
                        x: at,
                        y: cat_label_offset,
                        size: FONT_TICK,
                        anchor: Anchor::Middle,
                        rotate: false,
                        color: muted_color,
                    },
                    mark: LineSeg::new(at, plot.bottom(), at, plot.bottom() + TICK_LEN),
                }
            }
        })
        .collect();

    // 网格：沿类目方向延伸（竖向图是横向线，横向图是竖线）
    let grid = if spec.grid || spec.y.grid {
        value_ticks
            .iter()
            .map(|tick| {
                if horizontal {
                    LineSeg::new(tick.at, plot.y, tick.at, plot.bottom())
                } else {
                    LineSeg::new(plot.x, tick.at, plot.right(), tick.at)
                }
            })
            .collect()
    } else {
        Vec::new()
    };

    // ── 标题与轴标题 ────────────────────────────────────────────────────
    let title = if title_text.is_empty() {
        None
    } else {
        Some(Label {
            text: title_text.clone(),
            x: width * 0.5,
            y: PAD + FONT_TITLE * 0.95,
            size: FONT_TITLE,
            anchor: Anchor::Middle,
            rotate: false,
            color: text_color,
        })
    };

    let mut value_title = None;
    let mut cat_title = None;
    if horizontal {
        // 值轴在底部：标题居中放在刻度标签下面
        if !value_title_text.is_empty() {
            value_title = Some(Label {
                text: value_title_text.clone(),
                x: plot.x + plot.w * 0.5,
                y: plot.bottom() + TICK_LEN + 3.0 + cat_label_height + FONT_AXIS * 0.85,
                size: FONT_AXIS,
                anchor: Anchor::Middle,
                rotate: false,
                color: text_color,
            });
        }
        if !cat_title_text.is_empty() {
            cat_title = Some(Label {
                text: cat_title_text.clone(),
                x: PAD + FONT_AXIS * 0.8,
                y: plot.y + plot.h * 0.5,
                size: FONT_AXIS,
                anchor: Anchor::Middle,
                rotate: true,
                color: text_color,
            });
        }
    } else {
        if !value_title_text.is_empty() {
            value_title = Some(Label {
                text: value_title_text.clone(),
                x: PAD + FONT_AXIS * 0.8,
                y: plot.y + plot.h * 0.5,
                size: FONT_AXIS,
                anchor: Anchor::Middle,
                rotate: true,
                color: text_color,
            });
        }
        if !cat_title_text.is_empty() {
            cat_title = Some(Label {
                text: cat_title_text.clone(),
                x: plot.x + plot.w * 0.5,
                y: plot.bottom() + TICK_LEN + 3.0 + cat_label_height + FONT_AXIS * 0.85,
                size: FONT_AXIS,
                anchor: Anchor::Middle,
                rotate: false,
                color: text_color,
            });
        }
    }
    let value2_title = secondary.as_ref().and_then(|_| {
        if value2_title_text.is_empty() {
            return None;
        }
        Some(if horizontal {
            Label {
                text: value2_title_text,
                x: plot.x + plot.w * 0.5,
                y: plot.y - TICK_LEN - LABEL_GAP - FONT_AXIS * 0.2,
                size: FONT_AXIS,
                anchor: Anchor::Middle,
                rotate: false,
                color: text_color,
            }
        } else {
            Label {
                text: value2_title_text,
                x: plot.right() + secondary_axis_extra - FONT_AXIS * 0.2,
                y: plot.y + plot.h * 0.5,
                size: FONT_AXIS,
                anchor: Anchor::Middle,
                rotate: true,
                color: text_color,
            }
        })
    });

    // ── 标注 ────────────────────────────────────────────────────────────
    let annotations = spec
        .annotations
        .iter()
        .filter_map(|annotation| {
            let x_value = resolve_annotation_x(&annotation.x, &x_resolved)?;
            let (px, py) = point_px(
                DataPoint {
                    x: x_value,
                    y: annotation.y,
                },
                false,
            );
            let (label, arrow) = if horizontal {
                (
                    Label {
                        text: annotation.text.clone(),
                        x: px + 8.0,
                        y: py + FONT_TICK * 0.36,
                        size: FONT_TICK,
                        anchor: Anchor::Start,
                        rotate: false,
                        color: text_color,
                    },
                    annotation.arrow.then(|| LineSeg::new(px + 5.0, py, px + 1.0, py)),
                )
            } else {
                (
                    Label {
                        text: annotation.text.clone(),
                        x: px,
                        y: py - 10.0,
                        size: FONT_TICK,
                        anchor: Anchor::Middle,
                        rotate: false,
                        color: text_color,
                    },
                    annotation.arrow.then(|| LineSeg::new(px, py - 8.0, px, py - 2.0)),
                )
            };
            Some(AnnotationMark { label, arrow })
        })
        .collect();

    // ── 图例 ────────────────────────────────────────────────────────────
    let mut legend = Vec::new();
    if has_legend {
        let build = |x: f32, y: f32, kind: SeriesKind, name: &str, color: Rgb| LegendItem {
            marker: Rect {
                x,
                y: y + (LEGEND_ROW_H - LEGEND_MARKER_H) * 0.5,
                w: LEGEND_MARKER_W,
                h: LEGEND_MARKER_H,
            },
            kind,
            label: Label {
                text: name.to_string(),
                x: x + LEGEND_MARKER_W + LABEL_GAP,
                y: y + LEGEND_ROW_H * 0.5 + FONT_LEGEND * 0.36,
                size: FONT_LEGEND,
                anchor: Anchor::Start,
                rotate: false,
                color: text_color,
            },
            color,
        };
        match legend_pos {
            LegendPos::Right => {
                let start_x = plot.right()
                    + LABEL_GAP * 2.0
                    + if secondary.is_some() {
                        TICK_LEN + 3.0 + value2_label_width
                    } else {
                        0.0
                    };
                let mut column_x = start_x;
                for (column, indexes) in legend_columns.iter().enumerate() {
                    for (row, index) in indexes.iter().enumerate() {
                        let (kind, name, color) = &entries[*index];
                        let y = plot.y + row as f32 * LEGEND_ROW_H;
                        legend.push(build(column_x, y, *kind, name, *color));
                    }
                    column_x += legend_column_widths[column] + LEGEND_COL_GAP;
                }
            }
            LegendPos::Bottom => {
                let top = plot.bottom() + TICK_LEN + cat_label_height + LABEL_GAP
                    + FONT_AXIS * if bottom_axis_title.is_empty() { 0.0 } else { LINE_HEIGHT };
                for (row, indexes) in legend_rows.iter().enumerate() {
                    let total: f32 = indexes
                        .iter()
                        .map(|index| entry_widths[*index] + LEGEND_ITEM_GAP)
                        .sum();
                    let mut x = ((width - total) * 0.5).max(PAD);
                    let y = top + row as f32 * LEGEND_ROW_H;
                    for index in indexes {
                        let (kind, name, color) = &entries[*index];
                        legend.push(build(x, y, *kind, name, *color));
                        x += entry_widths[*index] + LEGEND_ITEM_GAP;
                    }
                }
            }
        }
    }

    Ok(ChartLayout {
        width,
        height,
        plot,
        value_axis,
        value2_axis,
        cat_axis,
        grid,
        title,
        value_title,
        cat_title,
        value2_title,
        value_ticks,
        value2_ticks,
        cat_ticks,
        bars,
        lines,
        areas,
        markers,
        annotations,
        legend,
        shapes: Vec::new(),
        texts,
    })
}

/// 把 `count` 项按「每列最多 `max_rows` 行」切成若干列（返回每列的下标）。
pub(crate) fn wrap_columns(count: usize, max_rows: usize) -> Vec<Vec<usize>> {
    let max_rows = max_rows.max(1);
    if count == 0 {
        return Vec::new();
    }
    let columns = count.div_ceil(max_rows);
    // 均分：列数定了就把项摊平，避免最后一列只剩一项
    let per_column = count.div_ceil(columns);
    (0..columns)
        .map(|column| {
            let start = column * per_column;
            let end = ((column + 1) * per_column).min(count);
            (start..end).collect()
        })
        .filter(|column: &Vec<usize>| !column.is_empty())
        .collect()
}

/// 贪心折行：每项宽度加 `gap`，超过 `available` 就换行（返回每行的下标）。
pub(crate) fn wrap_rows(widths: &[f32], available: f32, gap: f32) -> Vec<Vec<usize>> {
    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut used = 0.0_f32;
    for (index, width) in widths.iter().enumerate() {
        let need = width + gap;
        if !current.is_empty() && used + need > available && available > 0.0 {
            rows.push(std::mem::take(&mut current));
            used = 0.0;
        }
        current.push(index);
        used += need;
    }
    if !current.is_empty() {
        rows.push(current);
    }
    rows
}

/// 把序列换算到数据空间（类目轴用索引，数值轴用数值或坐标对）。
fn data_points(series: &super::model::Series, x_resolved: &ResolvedX) -> Vec<DataPoint> {
    if let Some(function) = &series.function {
        // 没写 `from … to …` 时跟随 x 轴范围（类目轴退化为 0…n-1）
        let (from, to) = function.range.unwrap_or(match x_resolved {
            ResolvedX::Numeric(min, max) => (*min, *max),
            ResolvedX::Band(categories) => (0.0, categories.len().saturating_sub(1) as f64),
        });
        return function
            .expr
            .sample(from, to, function.samples)
            .into_iter()
            .map(|(x, y)| DataPoint { x, y })
            .collect();
    }
    if !series.points.is_empty() {
        return series
            .points
            .iter()
            .map(|(x, y)| DataPoint { x: *x, y: *y })
            .collect();
    }
    let count = series.values.len();
    series
        .values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let x = match x_resolved {
                ResolvedX::Band(_) => index as f64,
                ResolvedX::Numeric(min, max) => {
                    if count <= 1 {
                        (min + max) * 0.5
                    } else {
                        min + (max - min) * index as f64 / (count - 1) as f64
                    }
                }
            };
            DataPoint { x, y: *value }
        })
        .collect()
}

/// 轴范围：显式给了就用；没给就从（该轴的）数据推断并圆整到刻度上。
fn resolve_domain<'a>(
    axis: &super::model::Axis,
    series: impl Iterator<Item = &'a super::model::Series>,
) -> (f64, f64) {
    if let Some((min, max)) = axis.range {
        return if max > min { (min, max) } else { (min, min + 1.0) };
    }
    // 有自定义刻度时，范围就取自定义刻度的最小/最大
    if !axis.custom_ticks.is_empty() {
        let mut low = f64::INFINITY;
        let mut high = f64::NEG_INFINITY;
        for (value, _) in &axis.custom_ticks {
            low = low.min(*value);
            high = high.max(*value);
        }
        if low.is_finite() && high.is_finite() && high > low {
            return (low, high);
        }
    }
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    for series in series {
        if series.points.is_empty() {
            for value in &series.values {
                low = low.min(*value);
                high = high.max(*value);
            }
        } else {
            for (_, value) in &series.points {
                low = low.min(*value);
                high = high.max(*value);
            }
        }
    }
    if !low.is_finite() || !high.is_finite() {
        return (0.0, 1.0);
    }
    ticks::nice_domain(low, high, Y_TICK_COUNT)
}

/// 刻度值：自定义刻度 > 显式间距 > d3 圆整刻度。
fn resolve_tick_values(axis: &super::model::Axis, min: f64, max: f64) -> Vec<f64> {
    if !axis.custom_ticks.is_empty() {
        let mut values: Vec<f64> = axis
            .custom_ticks
            .iter()
            .map(|(value, _)| *value)
            .filter(|value| *value >= min - 1e-9 && *value <= max + 1e-9)
            .collect();
        values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        if !values.is_empty() {
            return values;
        }
    }
    if let Some(step) = axis.spacing {
        let values = ticks::ticks_with_spacing(min, max, step);
        if !values.is_empty() {
            return values;
        }
    }
    let values = ticks::ticks(min, max, Y_TICK_COUNT);
    if values.is_empty() {
        vec![min, max]
    } else {
        values
    }
}

/// 单个刻度值的标签文本（自定义刻度优先）。
fn tick_label(axis: &super::model::Axis, value: f64) -> String {
    for (custom, text) in &axis.custom_ticks {
        if (custom - value).abs() < 1e-9 {
            return text.clone();
        }
    }
    ticks::format_tick(value)
}

/// x 轴：显式类目/数值优先；只给了标题或什么都没给时，按序列长度推断成 1…n 的类目轴。
fn resolve_x(spec: &Spec) -> ResolvedX {
    match spec.x.as_ref() {
        Some(XAxis::Band { categories, .. }) if !categories.is_empty() => {
            ResolvedX::Band(categories.clone())
        }
        Some(XAxis::Linear { min, max, .. }) => {
            let (min, max) = if max > min { (*min, *max) } else { (*min, min + 1.0) };
            ResolvedX::Numeric(min, max)
        }
        _ => {
            let has_pairs = spec.series.iter().any(|series| !series.points.is_empty());
            if has_pairs {
                let mut low = f64::INFINITY;
                let mut high = f64::NEG_INFINITY;
                for series in &spec.series {
                    for (x, _) in &series.points {
                        low = low.min(*x);
                        high = high.max(*x);
                    }
                }
                if low.is_finite() && high.is_finite() {
                    return if low == high {
                        ResolvedX::Numeric(low - 1.0, high + 1.0)
                    } else {
                        let (low, high) = ticks::nice(low, high, X_TICK_COUNT);
                        ResolvedX::Numeric(low, high)
                    };
                }
            }
            let count = spec
                .series
                .iter()
                .map(|series| series.len())
                .max()
                .unwrap_or(1)
                .max(1);
            ResolvedX::Band((1..=count).map(|index| index.to_string()).collect())
        }
    }
}

/// x 轴标题：显式给的就用；推断出来的（1…n）不写标题。
fn x_resolved_title(spec: &Spec) -> String {
    match spec.x.as_ref() {
        Some(XAxis::Band { categories, title }) if !categories.is_empty() => {
            title.trim().to_string()
        }
        Some(XAxis::Linear { title, .. }) => title.trim().to_string(),
        Some(XAxis::Auto { title }) => title.trim().to_string(),
        _ => String::new(),
    }
}

/// 标注的 x：类目轴上按类目名匹配，数值轴上按数字解析。
fn resolve_annotation_x(text: &str, x_resolved: &ResolvedX) -> Option<f64> {
    let text = text.trim();
    match x_resolved {
        ResolvedX::Band(categories) => {
            if let Some(index) = categories.iter().position(|name| name == text) {
                return Some(index as f64);
            }
            if let Some(index) = categories
                .iter()
                .position(|name| name.eq_ignore_ascii_case(text))
            {
                return Some(index as f64);
            }
            text.parse::<f64>().ok()
        }
        ResolvedX::Numeric(..) => text.parse::<f64>().ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chart::syntax;

    fn layout_of(source: &str) -> ChartLayout {
        let spec = syntax::parse(source).expect("源码应能解析");
        compute(&spec, &Theme::default()).expect("应能完成布局")
    }

    #[test]
    fn band_chart_fills_slot_width() {
        let layout = layout_of("xychart\nx-axis [A, B, C]\ny-axis 0 --> 100\nbar [10, 20, 30]\n");
        assert_eq!(layout.bars.len(), 3);
        for bar in &layout.bars {
            assert!(bar.rect.x >= layout.plot.x - 1.0);
            assert!(bar.rect.right() <= layout.plot.right() + 1.0);
        }
        assert!(layout.bars[0].rect.h < layout.bars[2].rect.h);
        assert_eq!(layout.cat_ticks.len(), 3);
    }

    #[test]
    fn numeric_axis_places_points_in_order() {
        let layout = layout_of(
            "xychart\nx-axis \"t\" -10 --> 10\nline [(-10,0), (0,25), (10,50)]\n",
        );
        let points = &layout.lines[0].points;
        assert_eq!(points.len(), 3);
        assert!((points[0].0 - layout.plot.x).abs() < 0.5, "首点贴左");
        assert!(
            (points[1].0 - (layout.plot.x + layout.plot.w * 0.5)).abs() < 0.5,
            "中点居中"
        );
        assert!((points[2].0 - layout.plot.right()).abs() < 0.5, "末点贴右");
        assert!(points[2].1 < points[0].1, "y 越大越靠上");
    }

    #[test]
    fn infers_domain_and_leaves_room_for_labels() {
        let layout = layout_of("xychart\nbar [45, 62, 58, 70]\n");
        assert!(layout.plot.x > PAD);
        assert!(layout.plot.bottom() < layout.height);
        assert!(layout.height > 200.0 && layout.width >= DEFAULT_WIDTH);
        assert_eq!(layout.cat_ticks.len(), 4);
    }

    #[test]
    fn grid_follows_axis_flag() {
        let plain = layout_of("xychart\nbar [1, 2, 3]\n");
        assert!(plain.grid.is_empty());
        let gridded = layout_of("xychart\nv-axis 0 --> 10 grid\nbar [1, 2, 3]\n");
        assert_eq!(gridded.grid.len(), gridded.value_ticks.len());
    }

    #[test]
    fn legend_only_lists_named_series() {
        let layout = layout_of("xychart\nbar \"营收\" [1, 2]\nline [3, 4]\nlegend right\n");
        assert_eq!(layout.legend.len(), 1);
        assert_eq!(layout.legend[0].label.text, "营收");
    }

    #[test]
    fn right_legend_wraps_into_columns() {
        // 14 条序列：单列排到 14 行会顶出画布，应折成两列
        let names: Vec<String> = (0..14).map(|index| format!("序列{index}")).collect();
        let mut source = String::from("xychart\nx-axis [A, B]\ny-axis 0 --> 10\n");
        for (index, name) in names.iter().enumerate() {
            source.push_str(&format!("line \"{name}\" [{index}, {}]\n", index + 1));
        }
        source.push_str("legend right\n");
        let layout = layout_of(&source);
        assert_eq!(layout.legend.len(), 14, "14 项都要有图例");
        // 第一列最多 10 行，剩下的另起一列（x 更大）
        let first_column_x = layout.legend[0].marker.x;
        let columns: Vec<f32> = layout
            .legend
            .iter()
            .map(|item| item.marker.x)
            .collect();
        let distinct: std::collections::BTreeSet<u32> =
            columns.iter().map(|x| x.round() as u32).collect();
        assert_eq!(distinct.len(), 2, "应恰好分成两列：{distinct:?}");
        let second_x = *distinct.iter().max().unwrap() as f32;
        assert!(second_x > first_column_x, "第二列应在右侧");
        // 每列的高度不超过 10 行
        let rows_in_first = layout
            .legend
            .iter()
            .filter(|item| (item.marker.x - first_column_x).abs() < 0.5)
            .count();
        assert_eq!(rows_in_first, 7, "均分成两列，每列 7 项");
        // 画布宽度要把两列都装下
        assert!(
            layout.width > second_x + 40.0,
            "画布 {} 应容纳第二列 {}",
            layout.width,
            second_x
        );
    }

    #[test]
    fn bottom_legend_wraps_into_rows() {
        let names: Vec<String> = (0..12)
            .map(|index| format!("很长的序列名字{index}"))
            .collect();
        let mut source = String::from("xychart\nx-axis [A, B]\ny-axis 0 --> 10\n");
        for (index, name) in names.iter().enumerate() {
            source.push_str(&format!("line \"{name}\" [{index}, {}]\n", index + 1));
        }
        source.push_str("legend bottom\n");
        let layout = layout_of(&source);
        assert_eq!(layout.legend.len(), 12);
        // 至少要两行：同一行内的 y 相同，行与行之间 y 递增
        let ys: std::collections::BTreeSet<u32> = layout
            .legend
            .iter()
            .map(|item| item.marker.y.round() as u32)
            .collect();
        assert!(ys.len() >= 2, "应折成多行，实际 {ys:?}");
        // 所有图例都在画布内
        for item in &layout.legend {
            assert!(
                item.label.y <= layout.height,
                "图例超出画布底部：{} > {}",
                item.label.y,
                layout.height
            );
        }
    }

    #[test]
    fn polar_legend_wraps_into_columns() {
        let slices: Vec<String> = (0..15).map(|index| format!("类别{index}: 1")).collect();
        let source = format!("pie \"多片\" [{}]\nlegend right\n", slices.join(", "));
        let spec = super::super::syntax::parse(&source).expect("应能解析");
        let layout = super::super::compute_layout(&spec, &Theme::default()).expect("应能布局");
        assert_eq!(layout.legend.len(), 15, "15 片都要有图例");
        let xs: std::collections::BTreeSet<u32> = layout
            .legend
            .iter()
            .map(|item| item.marker.x.round() as u32)
            .collect();
        assert_eq!(xs.len(), 2, "应折成两列：{xs:?}");
        for item in &layout.legend {
            assert!(
                item.label.y <= layout.height,
                "图例超出画布底部：{} > {}",
                item.label.y,
                layout.height
            );
        }
    }

    #[test]
    fn wrap_helpers_behave() {
        assert_eq!(wrap_columns(0, 10), Vec::<Vec<usize>>::new());
        assert_eq!(wrap_columns(3, 10), vec![vec![0, 1, 2]]);
        assert_eq!(wrap_columns(14, 10), vec![vec![0, 1, 2, 3, 4, 5, 6], vec![7, 8, 9, 10, 11, 12, 13]]);
        assert_eq!(
            wrap_rows(&[100.0, 100.0, 100.0], 250.0, 16.0),
            vec![vec![0, 1], vec![2]]
        );
        assert_eq!(wrap_rows(&[], 100.0, 1.0), Vec::<Vec<usize>>::new());
    }

    #[test]
    fn multiple_bar_series_are_grouped_without_overlap() {
        let layout = layout_of("xychart\nx-axis [A, B]\ny-axis 0 --> 10\nbar [1, 2]\nbar [3, 4]\n");
        assert_eq!(layout.bars.len(), 4);
        for bar in &layout.bars {
            assert!(bar.rect.x >= layout.plot.x - 0.5, "柱子左边界出界");
            assert!(bar.rect.right() <= layout.plot.right() + 0.5, "柱子右边界出界");
        }
        // 同类目的两根紧挨着，不同类目之间有空隙
        assert!((layout.bars[2].rect.x - (layout.bars[0].rect.x + layout.bars[0].rect.w)).abs() < 0.5);
        assert!(layout.bars[1].rect.x > layout.bars[2].rect.x + layout.bars[2].rect.w);
    }

    #[test]
    fn stacked_bars_pile_up_from_zero() {
        let grouped = layout_of("xychart\nx-axis [A]\ny-axis 0 --> 10\nbar [2]\nbar [3]\n");
        let stacked = layout_of(
            "xychart\nstackMode stacked\nx-axis [A]\ny-axis 0 --> 10\nbar [2]\nbar [3]\n",
        );
        // 并排：两根都不高；堆叠：第二根顶到 5，且两段首尾相接
        let zero = grouped.zero_line();
        assert!((grouped.bars[0].rect.h - grouped.bars[1].rect.h).abs() > 1.0);
        assert!(stacked.bars[1].rect.h > stacked.bars[0].rect.h);
        let first_top = stacked.bars[0].rect.y;
        let second_bottom = stacked.bars[1].rect.y + stacked.bars[1].rect.h;
        assert!(
            (first_top - second_bottom).abs() < 0.6,
            "堆叠段应首尾相接：{first_top} vs {second_bottom}（零点 {zero}）"
        );
    }

    #[test]
    fn area_polygon_starts_and_ends_on_the_baseline() {
        let layout = layout_of("xychart\nx-axis [A, B, C]\ny-axis 0 --> 10\narea \"面积\" [3, 6, 2]\n");
        assert_eq!(layout.areas.len(), 1);
        let polygon = &layout.areas[0].points;
        // 非堆叠：起点落在零线、然后 3 个数据点、收尾再回零线
        assert_eq!(polygon.len(), 5, "1 个底边起点 + 3 个数据点 + 1 个底边终点");
        let baseline = polygon[0].1;
        assert!((polygon[polygon.len() - 1].1 - baseline).abs() < 0.001, "首尾都应贴零线");
        assert!(
            (baseline - layout.plot.bottom()).abs() < 1.0,
            "y 轴从 0 起时零线就是绘图区底边（{baseline} vs {}）",
            layout.plot.bottom()
        );
        // 中间三个点就是数据点（比零线高）
        assert!(polygon[1].1 < baseline && polygon[2].1 < baseline && polygon[3].1 < baseline);
        assert!(polygon[2].1 < polygon[1].1, "6 比 3 更高");
    }

    #[test]
    fn scatter_emits_markers_with_shape() {
        let layout = layout_of(
            "xychart\nx-axis \"t\" 0 --> 10\ny-axis 0 --> 10\nscatter \"点\" [(1,2), (5,6)] <<triangle>>\n",
        );
        assert_eq!(layout.markers.len(), 2);
        assert_eq!(layout.markers[0].shape, Marker::Triangle);
        assert!(layout.markers[0].x < layout.markers[1].x);
        assert!(layout.markers[0].y > layout.markers[1].y);
    }

    #[test]
    fn horizontal_orientation_swaps_axes() {
        let vertical = layout_of("xychart\nx-axis [A, B, C]\ny-axis 0 --> 10\nbar [2, 5, 9]\n");
        let horizontal =
            layout_of("xychart horizontal\nx-axis [A, B, C]\ny-axis 0 --> 10\nbar [2, 5, 9]\n");
        // 竖向：柱子高度随值变；横向：柱子宽度随值变、行高一致
        assert!(vertical.bars[2].rect.h > vertical.bars[0].rect.h);
        assert!(horizontal.bars[2].rect.w > horizontal.bars[0].rect.w);
        assert!((horizontal.bars[2].rect.h - horizontal.bars[0].rect.h).abs() < 0.5);
        // 横向图的类目标签在左边（标签 x 在绘图区左侧）
        assert!(horizontal.cat_ticks[0].label.x < horizontal.plot.x);
        assert_eq!(horizontal.cat_ticks[0].label.anchor, Anchor::End);
        // 值刻度在底部
        assert!(horizontal.value_ticks[0].label.y > horizontal.plot.bottom());
    }

    #[test]
    fn secondary_axis_gets_its_own_ticks() {
        let layout = layout_of(
            "xychart\nx-axis [A, B]\nv-axis \"营收\" 0 --> 100\nv2-axis \"份额\" 0 --> 50\n\
             bar \"营收\" [45, 62]\nline \"份额\" [15, 20] v2\n",
        );
        assert!(!layout.value2_ticks.is_empty());
        assert!(layout.value2_axis.is_some());
        // 副轴刻度在右侧
        assert!(layout.value2_ticks[0].label.x > layout.plot.right());
        assert_eq!(layout.value2_ticks[0].label.anchor, Anchor::Start);
    }

    #[test]
    fn annotations_resolve_category_names() {
        let layout = layout_of(
            "xychart\nx-axis [Q1, Q2]\ny-axis 0 --> 100\nbar [45, 62]\n\
             annotation \"峰值\" at (Q2, 83) <<arrow>>\n",
        );
        assert_eq!(layout.annotations.len(), 1);
        let mark = &layout.annotations[0];
        assert_eq!(mark.label.text, "峰值");
        assert!(mark.label.x > layout.plot.x + layout.plot.w * 0.6, "应落在 Q2 附近");
        assert!(mark.arrow.is_some());
    }

    #[test]
    fn custom_ticks_replace_generated_labels() {
        let layout = layout_of(
            "xychart\nx-axis [A, B]\nv-axis 0 --> 100 ticks [0:\"差\", 50:\"中\", 100:\"好\"]\nbar [30, 90]\n",
        );
        let labels: Vec<&str> = layout
            .value_ticks
            .iter()
            .map(|tick| tick.label.text.as_str())
            .collect();
        assert_eq!(labels, vec!["差", "中", "好"]);
    }

    #[test]
    fn thins_category_labels_that_would_collide() {
        let categories: Vec<String> = (0..40).map(|index| format!("类别{index}")).collect();
        let values: Vec<&str> = (0..40).map(|_| "5").collect();
        let source = format!(
            "xychart\nx-axis [{}]\ny-axis 0 --> 10\nbar [{}]\n",
            categories.join(", "),
            values.join(", ")
        );
        let layout = layout_of(&source);
        assert_eq!(layout.cat_ticks.len(), 40);
        let shown: Vec<&Tick> = layout
            .cat_ticks
            .iter()
            .filter(|tick| !tick.label.text.is_empty())
            .collect();
        assert!(shown.len() < 40, "标签应被抽稀，实际 {}", shown.len());
        assert!(shown.len() >= 5, "抽稀后仍要有足够标签，实际 {}", shown.len());
        for pair in shown.windows(2) {
            assert!(pair[1].at - pair[0].at >= 40.0, "标签仍然过密");
        }
    }

    impl ChartLayout {
        fn zero_line(&self) -> f32 {
            if (self.cat_axis.x1 - self.cat_axis.x2).abs() > (self.cat_axis.y1 - self.cat_axis.y2).abs()
            {
                self.cat_axis.y1
            } else {
                self.cat_axis.x1
            }
        }
    }
}
