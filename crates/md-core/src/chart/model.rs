//! XY 图表的数据模型：语法解析的结果，也是布局与绘制的唯一输入。
//!
//! 结构对齐 Mermaid `packages/diagram-xychart/src/model.ts`：x 轴分「类目轴」与「数值轴」
//! 两型（Mermaid 的 `band` / `linear`），序列只带值或坐标对，轴的范围要么显式给出、
//! 要么从数据推断。PlantUML `@startchart` 的写法（`h-axis` / `v-axis` / `bar` / `line` /
//! `scatter` / `area` / `stackMode` / `v2-axis` / `annotation`）解析成同一套模型。

use crate::theme::Rgb;

/// x 轴的三型。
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

/// 数值轴（y 轴 / 副 y 轴）：范围可以显式给出，也可以留空由数据推断。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Axis {
    pub title: String,
    /// 显式范围 `min --> max`；`None` 表示从数据推断。
    pub range: Option<(f64, f64)>,
    /// 显式刻度间距（PlantUML 的 `spacing 20`）。
    pub spacing: Option<f64>,
    /// 自定义刻度标签（PlantUML 的 `ticks [0:"Poor", 50:"Average"]`）。
    pub custom_ticks: Vec<(f64, String)>,
    /// 该轴要不要画网格线。
    pub grid: bool,
}

/// 序列的图形种类。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SeriesKind {
    Bar,
    #[default]
    Line,
    /// 面积图：折线与零基准之间的填充
    Area,
    /// 散点图
    Scatter,
}

impl SeriesKind {
    /// 图例标记是否画成线段（折线 / 面积用线段，柱与散点用色块）
    pub fn is_stroke_marker(self) -> bool {
        matches!(self, Self::Line)
    }
}

/// 散点标记形状。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Marker {
    #[default]
    Circle,
    Square,
    Triangle,
    Diamond,
}

/// 函数采样序列：`line (t, 0.5*t*t) samples 41`。
///
/// 采样点要等 x 轴范围定了才算得出来（`x-axis -6.5 --> 6.5` 与 `0 --> 10` 的画法不同），
/// 所以这里只保存表达式与采样参数，真正的求值交给布局层。
#[derive(Clone, Debug, PartialEq)]
pub struct FunctionSeries {
    pub expr: super::expr::Expr,
    /// 显式区间（`from -10 to 10`）；`None` 表示跟随 x 轴范围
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
    /// 坐标对数据：`[(-10,0), (2,10)]`，非空时优先按 x 定位。
    pub points: Vec<(f64, f64)>,
    /// 函数采样（与上面两种互斥）
    pub function: Option<FunctionSeries>,
    /// 挂到副轴上（PlantUML 的 `v2` 后缀）
    pub axis2: bool,
    /// 散点标记形状
    pub marker: Marker,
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

/// 图表方向。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Orientation {
    /// 类目沿横轴、数值沿纵轴（默认）
    #[default]
    Vertical,
    /// 类目沿纵轴、数值沿横轴（PlantUML / Mermaid 的 `orientation horizontal`）
    Horizontal,
}

/// 多序列堆叠方式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StackMode {
    #[default]
    Grouped,
    Stacked,
}

/// 一条标注（PlantUML `annotation "峰值" at (Q5, 83) <<arrow>>`）。
#[derive(Clone, Debug, PartialEq)]
pub struct Annotation {
    pub text: String,
    /// x 可以是类目名，也可以是数值（统一存原文，解析时再定）
    pub x: String,
    pub y: f64,
    /// 是否画一条指向数据点的箭头
    pub arrow: bool,
}

/// 一张 XY 图表的完整描述。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spec {
    pub title: String,
    pub x: Option<XAxis>,
    pub y: Axis,
    /// 副 y 轴（右侧刻度）
    pub y2: Option<Axis>,
    pub orientation: Orientation,
    pub stack: StackMode,
    /// 全图网格开关（独立的 `grid` 语句 / 轴上的 `grid` 修饰词都会置位）
    pub grid: bool,
    pub legend: Option<LegendPos>,
    pub series: Vec<Series>,
    pub annotations: Vec<Annotation>,
}

impl Spec {
    /// 是否有需要进图例的序列（有名字的才算）。
    pub fn legend_entries(&self) -> usize {
        self.series
            .iter()
            .filter(|series| !series.name.trim().is_empty())
            .count()
    }

    /// 是否用到副轴。
    pub fn uses_secondary_axis(&self) -> bool {
        self.series.iter().any(|series| series.axis2)
    }
}
