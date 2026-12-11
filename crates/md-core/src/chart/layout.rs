//! 布局：先把所有文字量出来，再按「标题 → 图例 → 轴 → 绘图区」的顺序分配空间，
//! 最后把数据点换算成像素坐标。
//!
//! 顺序与 Mermaid 的 `layout/layout.ts` 一致（它顶部注释写的就是这个分配次序），只是这里
//! 没有 DOM 与 d3，长度全部来自常量表 + 真实文本测量。
//!
//! 只做**竖向**笛卡尔图：横向、堆叠、面积、散点、标注、副轴、饼图、雷达图都在
//! `plantuml-core` 里（见 `model.rs` 顶部说明），本内核不再重复实现。

use crate::theme::{Rgb, Theme};

use super::measure::Measurer;
use super::model::{LegendPos, SeriesKind, Spec, XAxis};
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
/// 数据点标签与点的距离
const VALUE_LABEL_OFFSET: f32 = 4.0;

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

/// 一个刻度：位置 + 标签 + 刻度短线。
#[derive(Clone, Debug)]
pub struct Tick {
    pub at: f32,
    pub label: Label,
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
    /// 值轴轴线（左侧竖线）
    pub value_axis: LineSeg,
    /// 类目轴轴线（穿零值那条，零不在范围内就贴边）
    pub cat_axis: LineSeg,
    pub grid: Vec<LineSeg>,
    pub title: Option<Label>,
    pub value_title: Option<Label>,
    pub cat_title: Option<Label>,
    pub value_ticks: Vec<Tick>,
    pub cat_ticks: Vec<Tick>,
    pub bars: Vec<Bar>,
    pub lines: Vec<Polyline>,
    pub legend: Vec<LegendItem>,
    /// 自由摆放的文字（数据点标签）
    pub texts: Vec<Label>,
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

    // ── 轴定义 ─────────────────────────────────────────────────────────
    let x_resolved = resolve_x(spec);
    let (y_min, y_max) = resolve_domain(&spec.y, &spec.series);
    let y_values = resolve_tick_values(&spec.y, y_min, y_max);

    // ── 数据点（数据空间）────────────────────────────────────────────────
    let series_points: Vec<Vec<DataPoint>> = spec
        .series
        .iter()
        .map(|series| data_points(series, &x_resolved))
        .collect();

    // ── 先量文字 ────────────────────────────────────────────────────────
    let value_labels: Vec<(f64, String)> = y_values
        .iter()
        .map(|value| (*value, tick_label(*value)))
        .collect();
    let value_label_width = value_labels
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
    // 右侧图例：竖排到底就换列（按固定行数上限，免得「行数取决于绘图区高度、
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
    let cat_label_height = FONT_TICK * LINE_HEIGHT;

    let mut left = PAD + value_label_width + TICK_LEN + LABEL_GAP;
    if !value_title_text.is_empty() {
        left += FONT_AXIS * LINE_HEIGHT;
    }
    let legend_right_w = if legend_pos == LegendPos::Right && has_legend {
        legend_text_width + LEGEND_COL_GAP + PAD
    } else {
        0.0
    };
    let right = PAD + legend_right_w;

    let mut bottom = TICK_LEN + 3.0 + cat_label_height + LABEL_GAP * 0.5;
    if !cat_title_text.is_empty() {
        bottom += FONT_AXIS * LINE_HEIGHT + 2.0;
    }
    let legend_bottom_h = if legend_pos == LegendPos::Bottom && has_legend {
        LEGEND_ROW_H * legend_bottom_rows + LABEL_GAP
    } else {
        0.0
    };
    bottom += legend_bottom_h;

    let top = PAD + if title_text.is_empty() { 0.0 } else { FONT_TITLE * LINE_HEIGHT };

    // 画布宽度：装得下就用默认宽度，装不下就加宽
    let need_width = left + MIN_PLOT_WIDTH + right;
    let width = DEFAULT_WIDTH.max(need_width);
    let plot_w = width - left - right;
    // 高度：按 16:9 给个舒服的比例，但保证绘图区不至于太矮
    let plot_h = (plot_w * 0.55).clamp(160.0, 420.0);
    let height = top + plot_h + bottom;
    let plot = Rect {
        x: left,
        y: top,
        w: plot_w,
        h: plot_h,
    };

    // ── 值轴刻度与网格 ──────────────────────────────────────────────────
    let to_y = scale::linear_px((y_min, y_max), (plot.bottom(), plot.y));
    let grid_on = spec.grid || spec.y.grid;
    let muted_color = theme.muted;
    let text_color = theme.text;

    let mut value_ticks = Vec::with_capacity(value_labels.len());
    let mut grid = Vec::new();
    for (value, text) in &value_labels {
        let y = to_y(*value);
        value_ticks.push(Tick {
            at: y,
            label: Label {
                text: text.clone(),
                x: plot.x - TICK_LEN - LABEL_GAP,
                y: y + FONT_TICK * 0.36,
                size: FONT_TICK,
                anchor: Anchor::End,
                rotate: false,
                color: muted_color,
            },
            mark: LineSeg::new(plot.x - TICK_LEN, y, plot.x, y),
        });
        if grid_on {
            grid.push(LineSeg::new(plot.x, y, plot.right(), y));
        }
    }

    // ── 类目轴 ──────────────────────────────────────────────────────────
    let zero_y = (to_y(0.0) as f32).clamp(plot.y, plot.bottom());
    let cat_axis = LineSeg::new(plot.x, zero_y, plot.right(), zero_y);
    let value_axis = LineSeg::new(plot.x, plot.y, plot.x, plot.bottom());

    // 类目位置：柱图与折线都按「格内居中」取，第一根柱子才不会有一半探出坐标轴
    let centers = match &x_resolved {
        ResolvedX::Band(categories) => {
            scale::band_centers_inset_px(categories.len(), (plot.x, plot.right()))
        }
        ResolvedX::Numeric(min, max) => {
            let mapper = scale::linear_px((*min, *max), (plot.x, plot.right()));
            cat_labels
                .iter()
                .map(|(value, _)| mapper(*value))
                .collect()
        }
    };
    let x_position = |value: f64| -> f32 {
        match &x_resolved {
            ResolvedX::Band(_) => {
                let index = value.round().max(0.0) as usize;
                centers
                    .get(index)
                    .copied()
                    .unwrap_or_else(|| plot.x + plot.w * 0.5)
            }
            ResolvedX::Numeric(min, max) => {
                scale::linear_px((*min, *max), (plot.x, plot.right()))(value)
            }
        }
    };

    // 槽宽：类目轴按类目数均分；数值轴按最大点数近似
    let max_points = spec.series.iter().map(|series| series.len()).max().unwrap_or(1);
    let slot = match &x_resolved {
        ResolvedX::Band(categories) => {
            scale::band_slot_px(categories.len().max(1), (plot.x, plot.right()))
        }
        ResolvedX::Numeric(..) => plot.w / max_points.max(1) as f32,
    };
    // 类目多到标签会挤在一起时，隔几个显示一个（刻度线仍全画，只省掉标签）
    let label_stride = if let ResolvedX::Band(_) = x_resolved {
        if slot > 0.0 && cat_label_width + 8.0 > slot {
            ((cat_label_width + 8.0) / slot).ceil() as usize
        } else {
            1
        }
    } else {
        1
    };

    let x_label_top = plot.bottom() + TICK_LEN + LABEL_GAP * 0.5 + 2.0;
    let mut cat_ticks = Vec::with_capacity(cat_labels.len());
    for (index, (value, text)) in cat_labels.iter().enumerate() {
        let at = match &x_resolved {
            ResolvedX::Band(_) => centers
                .get(index)
                .copied()
                .unwrap_or_else(|| plot.x + plot.w * 0.5),
            ResolvedX::Numeric(..) => x_position(*value),
        };
        let text = if label_stride > 1 && index % label_stride != 0 {
            String::new()
        } else {
            text.clone()
        };
        cat_ticks.push(Tick {
            at,
            label: Label {
                text,
                x: at,
                y: x_label_top + FONT_TICK * 0.78,
                size: FONT_TICK,
                anchor: Anchor::Middle,
                rotate: false,
                color: muted_color,
            },
            mark: LineSeg::new(at, plot.bottom(), at, plot.bottom() + TICK_LEN),
        });
    }

    // ── 柱与折线 ────────────────────────────────────────────────────────
    let bar_series: Vec<usize> = spec
        .series
        .iter()
        .enumerate()
        .filter(|(_, series)| series.kind == SeriesKind::Bar)
        .map(|(index, _)| index)
        .collect();
    let group_count = bar_series.len().max(1);
    let bar_width = (slot * BAR_FILL_RATIO) / group_count as f32;

    let mut bars = Vec::new();
    let mut lines = Vec::new();
    let mut texts: Vec<Label> = Vec::new();

    for (series_index, series) in spec.series.iter().enumerate() {
        let color = series.color.unwrap_or(PALETTE[series_index % PALETTE.len()]);
        let points = &series_points[series_index];
        if series.kind == SeriesKind::Bar {
            let group = bar_series.iter().position(|index| *index == series_index).unwrap_or(0);
            for (point_index, point) in points.iter().enumerate() {
                let center = x_position(point.x);
                let x = center - slot * BAR_FILL_RATIO * 0.5 + bar_width * group as f32;
                let value_y = (to_y(point.y) as f32).clamp(plot.y, plot.bottom());
                let top = value_y.min(zero_y);
                let height = (value_y - zero_y).abs();
                bars.push(Bar {
                    rect: Rect {
                        x,
                        y: top,
                        w: bar_width,
                        h: height,
                    },
                    color,
                });
                // 柱子：标签写柱顶正中
                if let Some(label) = value_label(series, point_index, point.y) {
                    push_label(
                        &mut texts,
                        Label {
                            text: label,
                            x: x + bar_width * 0.5,
                            y: top - VALUE_LABEL_OFFSET,
                            size: FONT_TICK * 0.92,
                            anchor: Anchor::Middle,
                            rotate: false,
                            color,
                        },
                    );
                }
            }
        } else {
            let polyline: Vec<(f32, f32)> = points
                .iter()
                .map(|point| (x_position(point.x), to_y(point.y)))
                .collect();
            // 折线：标签写点的右上方（都居中会在「柱子托着折线」时叠字）
            for (point_index, point) in points.iter().enumerate() {
                if let Some(label) = value_label(series, point_index, point.y) {
                    push_label(
                        &mut texts,
                        Label {
                            text: label,
                            x: x_position(point.x) + VALUE_LABEL_OFFSET,
                            y: to_y(point.y) - VALUE_LABEL_OFFSET,
                            size: FONT_TICK * 0.92,
                            anchor: Anchor::Start,
                            rotate: false,
                            color,
                        },
                    );
                }
            }
            lines.push(Polyline {
                points: polyline,
                color,
            });
        }
    }

    // ── 标题与轴标题 ────────────────────────────────────────────────────
    let title = (!title_text.is_empty()).then(|| Label {
        text: title_text.clone(),
        x: width * 0.5,
        y: PAD + FONT_TITLE * 0.86,
        size: FONT_TITLE,
        anchor: Anchor::Middle,
        rotate: false,
        color: text_color,
    });
    let value_title = (!value_title_text.is_empty()).then(|| Label {
        text: value_title_text.clone(),
        x: PAD + FONT_AXIS * 0.86,
        y: plot.y + plot.h * 0.5,
        size: FONT_AXIS,
        anchor: Anchor::Middle,
        rotate: true,
        color: text_color,
    });
    let cat_title = (!cat_title_text.is_empty()).then(|| {
        let y = x_label_top + cat_label_height + FONT_AXIS * 0.86;
        Label {
            text: cat_title_text.clone(),
            x: plot.x + plot.w * 0.5,
            y,
            size: FONT_AXIS,
            anchor: Anchor::Middle,
            rotate: false,
            color: text_color,
        }
    });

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
                let mut column_x = plot.right() + LABEL_GAP * 2.0;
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
                let top = plot.bottom()
                    + TICK_LEN
                    + cat_label_height
                    + LABEL_GAP
                    + FONT_AXIS * if cat_title_text.is_empty() { 0.0 } else { LINE_HEIGHT };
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
        cat_axis,
        grid,
        title,
        value_title,
        cat_title,
        value_ticks,
        cat_ticks,
        bars,
        lines,
        legend,
        texts,
    })
}

/// 放一个数据标签；与已有标签挤在一起就往上挪（最多挪三档）。
///
/// 「柱子顶上写值 + 折线点右侧也写值」在同一位置上会叠字（柱子高 58、折线 60 时尤其明显），
/// 仅靠固定偏移解决不了，得看实际冲突。
fn push_label(texts: &mut Vec<Label>, mut label: Label) {
    const NUDGE: f32 = 15.0;
    for _ in 0..3 {
        let clash = texts.iter().any(|other| {
            (other.x - label.x).abs() < 26.0
                && (other.y - label.y).abs() < 13.0
                && other.size.max(label.size) > 0.0
        });
        if !clash {
            break;
        }
        label.y -= NUDGE;
    }
    texts.push(label);
}

/// 某个点要不要写标签，写什么。
fn value_label(series: &super::model::Series, index: usize, value: f64) -> Option<String> {
    if let Some(Some(text)) = series.labels.get(index) {
        if !text.trim().is_empty() {
            return Some(text.clone());
        }
    }
    series.show_values.then(|| ticks::format_tick(value))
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

/// 轴范围：显式给了就用；没给就从数据推断并圆整到刻度上。
fn resolve_domain(axis: &super::model::Axis, series: &[super::model::Series]) -> (f64, f64) {
    if let Some((min, max)) = axis.range {
        return if max > min { (min, max) } else { (min, min + 1.0) };
    }
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    for item in series {
        // 函数采样要等范围定了才算得出来，这里只能先估：按表达式在 [-5, 5] 上取样
        if let Some(function) = &item.function {
            for (_, value) in function.expr.sample(-5.0, 5.0, 64) {
                if value.is_finite() {
                    low = low.min(value);
                    high = high.max(value);
                }
            }
            continue;
        }
        if item.points.is_empty() {
            for value in &item.values {
                low = low.min(*value);
                high = high.max(*value);
            }
        } else {
            for (_, value) in &item.points {
                low = low.min(*value);
                high = high.max(*value);
            }
        }
    }
    if !low.is_finite() || !high.is_finite() {
        return (0.0, 1.0);
    }
    // 柱状图要从零起才有正确的视觉长度
    let has_bar = series.iter().any(|item| item.kind == SeriesKind::Bar);
    if has_bar && low > 0.0 {
        low = 0.0;
    }
    if has_bar && high < 0.0 {
        high = 0.0;
    }
    ticks::nice_domain(low, high, Y_TICK_COUNT)
}

/// 值轴刻度：显式范围就按 nice 生成，否则用同一套算法。
fn resolve_tick_values(axis: &super::model::Axis, min: f64, max: f64) -> Vec<f64> {
    let values = ticks::ticks(min, max, Y_TICK_COUNT);
    if values.is_empty() {
        vec![min, max]
    } else {
        let _ = axis;
        values
    }
}

/// 刻度标签：整数不带小数，其余按 format_tick。
fn tick_label(value: f64) -> String {
    ticks::format_tick(value)
}

/// 解析 x 轴形态（没写轴时按数据推断成类目轴）。
fn resolve_x(spec: &Spec) -> ResolvedX {
    match &spec.x {
        Some(XAxis::Band { categories, .. }) => ResolvedX::Band(categories.clone()),
        Some(XAxis::Linear { min, max, .. }) => {
            if *max > *min {
                ResolvedX::Numeric(*min, *max)
            } else {
                ResolvedX::Numeric(*min, *min + 1.0)
            }
        }
        Some(XAxis::Auto { .. }) | None => {
            // 有坐标对就用它的 x 范围；否则按最长序列的点数当类目
            let mut min = f64::INFINITY;
            let mut max = f64::NEG_INFINITY;
            let mut has_points = false;
            let mut max_len = 0usize;
            for series in &spec.series {
                if !series.points.is_empty() {
                    has_points = true;
                    for (x, _) in &series.points {
                        min = min.min(*x);
                        max = max.max(*x);
                    }
                }
                max_len = max_len.max(series.len());
            }
            if has_points && min.is_finite() && max.is_finite() && max > min {
                ResolvedX::Numeric(min, max)
            } else {
                ResolvedX::Band((1..=max_len.max(1)).map(|value| value.to_string()).collect())
            }
        }
    }
}

/// x 轴标题：类目轴/数值轴各自带的标题。
fn x_resolved_title(spec: &Spec) -> String {
    spec.x
        .as_ref()
        .map(|axis| axis.title().trim().to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout_of(source: &str) -> ChartLayout {
        let spec = super::super::syntax::parse(source).expect("应能解析");
        compute(&spec, &Theme::default()).expect("应能布局")
    }

    #[test]
    fn band_chart_fills_slot_width() {
        let layout = layout_of("xychart\nx-axis [A, B, C]\ny-axis 0 --> 10\nbar [1, 2, 3]\n");
        assert_eq!(layout.bars.len(), 3);
        for bar in &layout.bars {
            assert!(bar.rect.x >= layout.plot.x - 0.5);
            assert!(bar.rect.right() <= layout.plot.right() + 0.5);
        }
        // 三根柱子等宽、依次排开
        let width = layout.bars[0].rect.w;
        for bar in &layout.bars {
            assert!((bar.rect.w - width).abs() < 0.01);
        }
        assert!(layout.bars[1].rect.x > layout.bars[0].rect.right());
    }

    #[test]
    fn numeric_axis_places_points_in_order() {
        let layout = layout_of("xychart\nx-axis \"t\" 0 --> 10\ny-axis 0 --> 100\nline [0, 50, 100]\n");
        let points = &layout.lines[0].points;
        assert_eq!(points.len(), 3);
        assert!((points[0].0 - layout.plot.x).abs() < 0.5);
        assert!((points[2].0 - layout.plot.right()).abs() < 0.5);
        assert!(points[0].1 > points[2].1, "y 越大越靠上");
    }

    #[test]
    fn grid_follows_flags() {
        let with = layout_of("xychart\nx-axis [A]\ny-axis 0 --> 10\ngrid\nbar [5]\n");
        assert!(!with.grid.is_empty());
        let without = layout_of("xychart\nx-axis [A]\ny-axis 0 --> 10\nbar [5]\n");
        assert!(without.grid.is_empty());
        // 轴上的 grid 修饰词同样生效
        let on_axis = layout_of("xychart\nx-axis [A]\ny-axis 0 --> 10 grid\nbar [5]\n");
        assert!(!on_axis.grid.is_empty());
    }

    #[test]
    fn legend_only_lists_named_series() {
        let layout = layout_of("xychart\nx-axis [A]\ny-axis 0 --> 10\nbar \"有名字\" [1]\nline [2]\n");
        assert_eq!(layout.legend.len(), 1);
        assert_eq!(layout.legend[0].label.text, "有名字");
        // 没有名字时不画图例
        let bare = layout_of("xychart\nx-axis [A]\ny-axis 0 --> 10\nbar [1]\n");
        assert!(bare.legend.is_empty());
    }

    #[test]
    fn right_legend_wraps_into_columns() {
        let names: Vec<String> = (0..14).map(|index| format!("序列{index}")).collect();
        let mut source = String::from("xychart\nx-axis [A, B]\ny-axis 0 --> 10\n");
        for (index, name) in names.iter().enumerate() {
            source.push_str(&format!("line \"{name}\" [{index}, {}]\n", index + 1));
        }
        source.push_str("legend right\n");
        let layout = layout_of(&source);
        assert_eq!(layout.legend.len(), 14);
        let xs: std::collections::BTreeSet<u32> = layout
            .legend
            .iter()
            .map(|item| item.marker.x.round() as u32)
            .collect();
        assert_eq!(xs.len(), 2, "应折成两列：{xs:?}");
        for item in &layout.legend {
            assert!(item.label.x < layout.width, "图例超出画布：{}", item.label.x);
        }
    }

    #[test]
    fn bottom_legend_wraps_into_rows() {
        let names: Vec<String> = (0..12).map(|index| format!("第{index}条")).collect();
        let mut source = String::from("xychart\nx-axis [A]\ny-axis 0 --> 10\n");
        for (index, name) in names.iter().enumerate() {
            source.push_str(&format!("bar \"{name}\" [{index}]\n"));
        }
        source.push_str("legend bottom\n");
        let layout = layout_of(&source);
        let ys: std::collections::BTreeSet<u32> = layout
            .legend
            .iter()
            .map(|item| item.marker.y.round() as u32)
            .collect();
        assert!(ys.len() >= 2, "底部图例应折行：{ys:?}");
        for item in &layout.legend {
            assert!(item.label.y < layout.height, "图例超出画布底部");
        }
    }

    #[test]
    fn wrap_helpers_behave() {
        assert_eq!(wrap_columns(14, 10), vec![vec![0, 1, 2, 3, 4, 5, 6], vec![7, 8, 9, 10, 11, 12, 13]]);
        assert_eq!(wrap_columns(0, 10), Vec::<Vec<usize>>::new());
        // 两行、每行宽度 60、间距 10：可用 100 时每行放 1 项
        assert_eq!(wrap_rows(&[60.0, 60.0], 100.0, 10.0), vec![vec![0], vec![1]]);
    }

    #[test]
    fn function_sampling_follows_x_range() {
        let layout = layout_of("xychart\nx-axis \"t\" -6.5 --> 6.5\ny-axis -1.5 --> 1.5\nline \"sin\" (t, sin(t)) samples 65\n");
        let points = &layout.lines[0].points;
        assert_eq!(points.len(), 65);
        assert!((points[0].0 - layout.plot.x).abs() < 0.5);
        assert!((points[64].0 - layout.plot.right()).abs() < 0.5);
        // 采样点都落在绘图区内
        for (x, y) in points {
            assert!(*x >= layout.plot.x - 0.5 && *x <= layout.plot.right() + 0.5);
            assert!(*y >= layout.plot.y - 0.5 && *y <= layout.plot.bottom() + 0.5);
        }
    }

    #[test]
    fn value_labels_are_emitted() {
        let layout = layout_of("xychart\nx-axis [A, B]\ny-axis 0 --> 10\nbar \"s\" [5 \"峰值\", 6]\nline \"l\" [3, 4] labels\n");
        let texts: Vec<&str> = layout.texts.iter().map(|label| label.text.as_str()).collect();
        // 逐点标签优先于数值：`5 "峰值"` 只写「峰值」，不是「5」
        assert!(texts.contains(&"峰值"), "{texts:?}");
        assert!(!texts.contains(&"5"), "有自定义文字时不该再写数值：{texts:?}");
        // 没有逐点标签、但写了 `labels` 的序列：每个点都写数值
        assert!(texts.contains(&"3") && texts.contains(&"4"), "{texts:?}");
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
        assert_eq!(layout.cat_ticks.len(), 40, "刻度线一根不少");
        let shown = layout
            .cat_ticks
            .iter()
            .filter(|tick| !tick.label.text.is_empty())
            .count();
        assert!(shown < 40 && shown >= 5, "标签应抽稀，实际 {shown}");
    }

    #[test]
    fn multiple_bar_series_are_grouped() {
        let layout = layout_of("xychart\nx-axis [A, B]\ny-axis 0 --> 10\nbar [1, 2]\nbar [3, 4]\n");
        assert_eq!(layout.bars.len(), 4);
        for bar in &layout.bars {
            assert!(bar.rect.x >= layout.plot.x - 0.5);
            assert!(bar.rect.right() <= layout.plot.right() + 0.5);
        }
        // 同一类目的两根紧挨着
        assert!((layout.bars[2].rect.x - layout.bars[0].rect.right()).abs() < 0.5);
        assert!((layout.bars[3].rect.x - layout.bars[1].rect.right()).abs() < 0.5);
    }

    #[test]
    fn negative_values_grow_down_from_zero() {
        let layout = layout_of("xychart\nx-axis [A, B]\ny-axis -20 --> 20\nbar [10, -10]\n");
        assert_eq!(layout.bars.len(), 2);
        // 零线在绘图区中间
        assert!((layout.cat_axis.y1 - (layout.plot.y + layout.plot.h * 0.5)).abs() < 2.0);
        // 正值柱在零线之上，负值柱在零线之下
        assert!(layout.bars[0].rect.bottom() <= layout.cat_axis.y1 + 0.5);
        assert!(layout.bars[1].rect.y >= layout.cat_axis.y1 - 0.5);
    }
}
