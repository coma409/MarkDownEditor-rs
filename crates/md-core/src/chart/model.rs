//! XY 图表的数据模型（**只覆盖 Mermaid 方言与我们的扩展**）。
//!
//! # 为什么只有这么点
//!
//! PlantUML `@startchart` 那一套（`bar`/`line`/`area`/`scatter`/`stackMode`/`annotation`/
//! `v2-axis`/`orientation`/`pie`/`donut`/`radar`/`ticks`/`spacing`）已经由 `plantuml-core`
//! 0.6 自带的 chart 引擎实现，且对上游 fixtures 100% 达标。这里再实现一遍属于重复劳动，
//! 所以**全部交回给 plantuml-core**（见 `diagram::render_svg_with_theme` 的路由）。
//!
//! 本内核只保留 plantuml-core 做不到的部分：
//!
//! 1. **Mermaid 的 `xychart` 方言**（`x-axis [甲, 乙]` 类目轴 / `x-axis "t" 0 --> 10` 数值轴）；
//! 2. **函数采样** `line "sin(t)" (t, sin(t)) samples 121`（PlantUML 没有这个语法）；
//! 3. 数值标签：`labels`（每点写数值）与 `[5 "峰值"]`（逐点自定义文字）；
//! 4. 图例自动换列 / 换行、跟随主题配色、异步光栅化。

use crate::theme::Rgb;

/// x 轴的三型（对应 Mermaid 的 band / linear，外加"只给标题、由数据决定"）。
#[derive(Clone, Debug, PartialEq)]
pub enum XAxis {
    /// 只给了标题（`x-axis "t"`）——数据由序列决定：没有坐标对就按 1…n 处理。
    Auto { title: String },
    /// 类目轴（Mermaid `band`）。
    Band { categories: Vec<String>, title: String },
    /// 数值轴（Mermaid `linear`）。
    Linear { min: f64, max: f64, title: String },
}

impl XAxis {
    pub fn title(&self) -> &str {
        match self {
            Self::Auto { title } | Self::Band { title, .. } | Self::Linear { title, .. } => title,
        }
    }
}

/// 数值轴（y 轴）：范围可以显式给出，也可以留空由数据推断。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Axis {
    pub title: String,
    /// 显式范围 `min --> max`；`None` 表示从数据推断。
    pub range: Option<(f64, f64)>,
    /// 该轴要不要画网格线。
    pub grid: bool,
}

/// 序列的图形种类（Mermaid 的 xychart 只有柱与折线）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SeriesKind {
    Bar,
    #[default]
    Line,
}

/// 函数采样序列：`line "sin(t)" (t, sin(t)) samples 121 [from a to b]`。
///
/// 采样点要等 x 轴范围定了才算得出来（`x-axis -6.5 --> 6.5` 与 `0 --> 10` 画法不同），
/// 所以这里只保存表达式与采样参数，真正的求值交给布局层。
#[derive(Clone, Debug, PartialEq)]
pub struct FunctionSeries {
    pub expr: super::expr::Expr,
    /// 显式区间（`from -10 to 10`）；`None` 表示跟随 x 轴范围。
    pub range: Option<(f64, f64)>,
    pub samples: usize,
}

/// 一条序列。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Series {
    pub kind: SeriesKind,
    pub name: String,
    pub color: Option<Rgb>,
    /// 索引式数据：`[45, 62, 58]`
    pub values: Vec<f64>,
    /// 坐标对数据：`[(2,10), (5,30)]`，非空时优先按 x 定位。
    pub points: Vec<(f64, f64)>,
    /// 逐点标签（`[5 "峰值", 6]` 里的 `峰值`），与数据点一一对应。
    pub labels: Vec<Option<String>>,
    /// `labels` 后缀：每个点都写数值。
    pub show_values: bool,
    /// 函数采样（与上面两种数据互斥）。
    pub function: Option<FunctionSeries>,
}

impl Series {
    /// 该序列在数据空间的点数。
    pub fn len(&self) -> usize {
        if let Some(function) = &self.function {
            function.samples
        } else if self.points.is_empty() {
            self.values.len()
        } else {
            self.points.len()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// 图例位置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegendPos {
    Right,
    Bottom,
}

/// 一张图表的完整描述。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spec {
    pub title: String,
    pub x: Option<XAxis>,
    pub y: Axis,
    /// 全图网格开关（独立的 `grid` 语句 / 轴上的 `grid` 修饰词都会置位）。
    pub grid: bool,
    pub legend: Option<LegendPos>,
    pub series: Vec<Series>,
}

impl Spec {
    /// 是否有需要进图例的序列（有名字的才算）。
    pub fn legend_entries(&self) -> usize {
        self.series
            .iter()
            .filter(|series| !series.name.trim().is_empty())
            .count()
    }
}
