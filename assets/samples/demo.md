# Markdown 编辑器 · 渲染能力样例

这份文件用于验证 Rust 重写后的渲染内核：**Markdown 结构、代码高亮、数学公式、Mermaid、PlantUML、XY 坐标图表** 是否能全部正确呈现。

## 一、文本与结构

普通段落，含 **加粗**、*斜体*、~~删除线~~、`行内代码`、[外链](https://www.rust-lang.org)。

> 引用块：换行测试
> 第二行继续。

- 无序列表 A
- 无序列表 B
  - 嵌套项 B-1
  - 嵌套项 B-2

1. 有序列表 1
2. 有序列表 2
3. 有序列表 3

- [x] 已完成的任务
- [ ] 未完成的任务

---

## 二、表格（GFM）

| 语言 | 用途 | 说明 |
| :--- | :---: | ---: |
| Rust | GUI 与渲染内核 | 40000 |
| TypeScript | 旧版前端（已移除） | 0 |
| Java | 旧版 PlantUML（已移除） | 0 |

## 三、代码高亮

```rust
fn main() {
    let theme = md_core::Theme::default();
    println!("正文 {}px", theme.body_px);
}
```

```typescript
interface Tab {
  id: number;
  title: string;
}
```

```python
def render(markdown: str) -> str:
    return markdown.upper()
```

```bash
cargo build --release
cargo test -p md-core
```

## 四、数学公式（KaTeX 的 Rust 实现）

行内公式：质能方程 $E = mc^2$，欧拉公式 $e^{i\pi} + 1 = 0$。

行间公式：

$$
\int_{0}^{+\infty} e^{-x^2}\,\mathrm{d}x = \frac{\sqrt{\pi}}{2}
$$

矩阵与分式：

$$
A = \begin{pmatrix} a & b \\ c & d \end{pmatrix},\qquad
\det(A) = ad - bc,\qquad
\frac{\partial f}{\partial x}
$$

## 五、Mermaid 图表

```mermaid
flowchart TD
    A[打开 Markdown 文件] --> B{解析器}
    B -->|comrak| C[块级/行内结构]
    C --> D[原生预览渲染]
    C --> E[自包含 HTML 导出]
    D --> F[egui 绘制]
    E --> G[浏览器查看]
```

```mermaid
sequenceDiagram
    participant 用户
    participant 编辑器
    participant 内核
    用户->>编辑器: 输入 Markdown
    编辑器->>内核: parse()
    内核-->>编辑器: Vec<Block>
    编辑器-->>用户: 实时预览
```

## 六、PlantUML 图表（不再需要 Java）

```plantuml
@startuml
Alice -> Bob: 同步请求
Bob --> Alice: 异步响应
Alice -> Bob: 再次请求
@enduml
```

```plantuml
@startuml
class Document {
  +title: String
  +path: Option<PathBuf>
  +text: String
  +dirty: bool
}
class Renderer {
  +render(blocks)
}
Document --> Renderer
@enduml
```

## 七、XY 坐标图表

两种写法、两条实现：

- `xychart` / `chart` 围栏里的 **Mermaid 方言** 走本仓库自实现的内核（PlantUML 解析不了它）；
- `plantuml` 围栏里的 **`@startchart`**（或 `chart` 围栏里写 PlantUML 关键字）交给 `plantuml-core`
  自带的 chart 引擎——那套能力它已完整实现，我们不再重复实现。

### 7.1 Mermaid 方言（自实现内核）

类目轴 + 柱 + 折线 + 图例：

```xychart
title 季度营收与目标（万元）
x-axis "季度" [Q1, Q2, Q3, Q4]
y-axis "金额" 0 --> 100
bar "营收" [45, 62, 58, 70] #3498db
line "目标" [50, 55, 60, 65] #e74c3c
legend right
```

数值轴 + 坐标对：

```xychart
title 采样点
x-axis "t" -10 --> 10
y-axis "f(t)" -10 --> 50
line "轨迹" [(-10,0), (2,10), (5,30), (8,45), (10,50)] #3498db
grid
```

负值与零线（x 轴自动落在零线上）：

```xychart
x-axis [一月, 二月, 三月, 四月]
y-axis "盈亏" -20 --> 20
bar "盈亏" [12, -8, 5, -15]
grid
```

函数采样（表达式由纯 Rust 求值，默认区间跟随 x 轴）：

```xychart
title 函数采样
x-axis "t" -6.5 --> 6.5
y-axis "f(t)" -1.5 --> 1.5
line "sin(t)" (t, sin(t)) samples 121 #3498db
line "cos(t)" (t, cos(t)) samples 121 #e74c3c
line "t/8" (t, t/8) samples 21 #95a5a6
legend bottom
```

数据点标签（`labels` 写数值，`5 "峰值"` 写自定义文字）：

```xychart
title 数值标签
x-axis [Q1, Q2, Q3, Q4]
y-axis 0 --> 100
bar "营收" [45, 62, 58, 70] #3498db labels
line "目标" [50 "低", 55 "中", 60 "偏高", 65] #e74c3c labels
legend right
```

图例多了会自动换列 / 换行（这里 14 条序列、右侧图例排成两列）：

```xychart
title 图例自动换列
x-axis [A, B, C]
y-axis 0 --> 100
line "系列01" [10, 20, 30]
line "系列02" [15, 25, 35]
line "系列03" [20, 30, 40]
line "系列04" [25, 35, 45]
line "系列05" [30, 40, 50]
line "系列06" [35, 45, 55]
line "系列07" [40, 50, 60]
line "系列08" [45, 55, 65]
line "系列09" [50, 60, 70]
line "系列10" [55, 65, 75]
line "系列11" [60, 70, 80]
line "系列12" [65, 75, 85]
line "系列13" [70, 80, 90]
line "系列14" [75, 85, 95]
legend right
```

### 7.2 PlantUML 方言（`@startchart`，由 plantuml-core 渲染）

面积 + 折线（索引式数据）：

```plantuml
@startchart
title 面积 / 折线
h-axis [1, 2, 3, 4, 5, 6]
v-axis "数值" 0 --> 20
area "填充" [3, 7, 5, 9, 6, 10] #4caf50
line "折线" [4, 8, 6, 10, 7, 11] #e74c3c
@endchart
```

散点（坐标对数据——PlantUML 要求同一张图的序列数据格式一致，所以坐标对要单独一张）：

```plantuml
@startchart
title 散点
h-axis "t" 0 --> 10
v-axis "y" 0 --> 20
scatter "采样" [(1,12), (4,14), (7,15)] #8e44ad
@endchart
```

堆叠柱（`stackMode stacked`）：

```plantuml
@startchart
title 堆叠柱
h-axis [Q1, Q2, Q3, Q4]
v-axis "营收" 0 --> 200
stackMode stacked
bar "产品A" [40, 55, 48, 62] #4a90d9
bar "产品B" [30, 42, 55, 48] #e0632f
bar "产品C" [20, 25, 30, 35] #4caf50
@endchart
```

横向条形图（`orientation horizontal`）：

```plantuml
@startchart
orientation horizontal
title 横向条形图
h-axis [华东, 华南, 华北, 西部]
v-axis "销售额（万元）" 0 --> 120
bar "本年" [95, 78, 62, 41] #3498db
@endchart
```

双轴（柱走主轴、线走副轴）+ 标注：

```plantuml
@startchart
title 双轴与标注
h-axis [Q1, Q2, Q3, Q4]
v-axis "营收（万）" 0 --> 100
v2-axis "份额（%）" 0 --> 50
bar "营收" [45, 62, 58, 70] #3498db
line "份额" [18, 24, 31, 38] #e74c3c v2
annotation "峰值" at (Q4, 70) <<arrow>>
@endchart
```

自定义刻度标签（`ticks [值:"标签"]`）：

```plantuml
@startchart
h-axis [差, 中, 良, 优]
v-axis "评分" 0 --> 100 ticks [0:"0分", 50:"50分", 100:"100分"]
bar "各档人数" [12, 38, 42, 20] #9c6ade
@endchart
```

饼图（扇区里可写数值与占比）：

```plantuml
@startchart
pie "空气组成" [Nitrogen: 78, Oxygen: 21, Argon: 1] labels percent
@endchart
```

环形图（`donut` 带内孔比例）：

```plantuml
@startchart
pie "代码行数占比" [Rust: 42000, TypeScript: 8000, 文档: 3000, 其它: 2000] donut 45% labels percent
@endchart
```

列表式数据（`pie "名"` 换行后写 `* 名称 : 值`）：

```plantuml
@startchart
pie "语言占比"
* Rust : 42000
* TypeScript : 8000
* 其它 : 2000
@endchart
```

雷达图（`a-axis` 角度类目、`r-axis` 径向刻度）：

```plantuml
@startchart
title 能力对比
radar "本季" [82, 70, 91, 63, 78, 85] #4caf50
radar "上季" [70, 65, 80, 70, 72, 66] #e0632f
a-axis [性能, 易用, 稳定, 文档, 生态, 价格]
r-axis 0 --> 100 spacing 25
@endchart
```

## 八、中文排版

中文段落应当正常显示，不出现方块字符。英文混排 Rust / KaTeX / Mermaid 应当对齐，标点「引号」、全角逗号，以及 1 + 1 = 2 这种半角混排都要正常。

行尾注释：以上内容覆盖了旧版全部渲染路径。
