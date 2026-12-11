<p align="center">
  <img src="assets/icon/icon-256.png" width="112" alt="图标">
</p>

# Rust Markdown 编辑器

[![release](https://img.shields.io/github/v/release/coma409/MarkDownEditor-rs?label=release)](https://github.com/coma409/MarkDownEditor-rs/releases/latest)
[![license](https://img.shields.io/github/license/coma409/MarkDownEditor-rs)](LICENSE)
![platform](https://img.shields.io/badge/platform-Windows%20x64-lightgrey)

一个左右分栏的 Markdown 编辑器：左边写源码，右边**原生实时预览**，可导出**自包含 HTML**。

全程只有 Rust：没有 WebView、没有 JavaScript、没有 Node、没有 Java。窗口、排版、
预览、文件读写都是 `eframe`/`egui` 直接绘制与处理，预览不是"生成 HTML 交给浏览器"，
而是把解析结果用 Rust 自绘成控件。

## 功能

**编辑**

- 多标签页，标签可改名、可关闭，标题显示 `*` 表示未保存
- 打开 / 保存 / 另存为 / 全部保存（`Ctrl+N` `Ctrl+O` `Ctrl+S` `Ctrl+Shift+S` `Ctrl+W`）
- 自动渲染开关（`Alt+Enter`）：关掉后编辑不触发重排，需要时按 `Ctrl+R` 手动渲染
- 三种浏览模式：**分栏**（默认）/ **仅源码** / **仅渲染**，用 `Ctrl+P` 循环切换，
  或走 编辑 → 浏览模式。切换只改"画哪几块"，文档、光标、滚动位置都不变
- 启动不预建空白标签，没有文档时显示引导页

**预览（全部 Rust 自绘）**

| 内容 | 实现 |
|---|---|
| Markdown | `comrak`：GFM 表格、任务列表、删除线、自动链接、脚注、上下标 |
| 数学公式 | `katex-native`（KaTeX 的 Rust 实现）：行内公式与正文**基线对齐**，含 CJK 字符 |
| 代码高亮 | `syntect`，按语言着色 |
| Mermaid | `mermaid-svg`，纯 Rust 渲染成 SVG 再光栅化 |
| PlantUML | `plantuml-core`，纯 Rust（**不需要 Java 和 Graphviz**） |
| XY 坐标图表 | 两种方言两条路：Mermaid 的 `xychart` 走自实现内核（类目/数值轴、柱/折线、坐标对、**函数采样**、数值标签、图例换列）；PlantUML 的 `@startchart` 交给 `plantuml-core`（面积/散点/堆叠/横向/双轴/标注/自定义刻度/饼图/环形图/雷达图） |
| 图片 | 本地相对路径、绝对路径、`data:` URI 里的 base64 内嵌图 |
| 表格 | 手绘等宽网格：列宽均分、同行等高、单元格垂直居中 |

**查找 / 替换**

- 底部停靠面板，`Ctrl+F` 查找、`Ctrl+H` 替换
- 区分大小写 / 全字匹配 / 正则（三者可组合）
- 结果列表显示**行号 + 所在行上下文**，命中片段单独着色
- **双击结果**跳到该处并选中文本，光标停在那里；列表在"上一个/下一个"时自动跟随
- 编辑器内所有命中上底色（当前命中琥珀色、其余浅黄）
- 打开面板时自动带入编辑区选中的文字

**左右分栏**

默认 **1:1**，而且**只有拖动中间分隔条才会改变比例**：

- 拖动窗口的四边或四角（缩放窗口）**永远不改变比例** —— 1:1 还是 1:1，只会等比例变宽变窄
- 拖动分隔条可把比例改成任意值（15%~85%），之后缩放窗口仍按你定的比例走
- **双击分隔条**恢复 1:1；状态栏会显示当前比例与这条提示

**同步滚动（按源码行号锚定）**

不是按比例联动，而是"编辑区视口顶部是第几行 ↔ 预览里该行的块在哪"双向对齐，
代码块/表格/公式高度不均匀也不会累积误差。只有真实用户滚动才联动，
面板开关、重排、内容变高变矮都不会把画面拽走。

**导出**

- 自包含 HTML：公式内联 SVG、代码内联着色、Mermaid/PlantUML/XY 图表内联 SVG、
  KaTeX 字体以 base64 内嵌，单文件即可分享

**XY 坐标图表**

图表这块是「两种方言、两条实现」，不重复造轮子：

| 写法 | 引擎 |
|---|---|
| `xychart` / `chart` 围栏里的 **Mermaid 方言** | 本仓库 `md-core::chart`（PlantUML 解析不了这个方言） |
| `plantuml` 围栏里的 **`@startchart`**（或 `chart` 围栏里写 PlantUML 关键字） | `plantuml-core` 自带的 chart 引擎（0.6.0 起内置，对上游 fixtures 100% 达标） |

自研内核只做 plantuml-core 给不了的事：Mermaid 方言、函数采样、数值/逐点标签、
图例自动换列换行、跟随主题配色、异步光栅化。

````text
```xychart
title 季度营收
x-axis "季度" [Q1, Q2, Q3, Q4]
y-axis "金额" 0 --> 100
bar "营收" [45, 62, 58, 70] #3498db
line "目标" [50, 55, 60, 65] #e74c3c
legend right
```
````

````text
```plantuml
@startchart
title 面积 / 折线
h-axis [1, 2, 3, 4]
v-axis "数值" 0 --> 20
area "填充" [3, 7, 5, 9] #4caf50
line "折线" [4, 8, 6, 10] #e74c3c
@endchart
```
````

Mermaid 方言支持：

- 轴：类目轴 `x-axis [甲, 乙]` 或数值轴 `x-axis "t" 0 --> 10`
- 序列：`bar` / `line`，可带名称（进图例）与颜色（`#rrggbb` / `#rgb`）
- 数据：索引式 `[45, 62, 58]`、坐标对 `[(2,10), (5,30)]`
- **函数采样**：`line "sin(t)" (t, sin(t)) samples 121`（表达式由纯 Rust 求值，
  支持 `+ - * / ^`、括号、`sin/cos/tan/sqrt/abs/exp/ln/log/floor/ceil/round`）
- 数值标签：`labels` 写每点数值，`[5 "峰值", 6]` 写单点自定义文字
- 其它：`title`、`grid`、`legend right|bottom`；范围含 0 时 x 轴自动落在零线上
- 文字用真实字形测量（`fontdb` + `rustybuzz`，与光栅化同一套字体），中文标签不会被裁
- 类目多到标签会挤在一起时自动抽稀；图例多了自动换列 / 换行

PlantUML 方言（`plantuml` 围栏 + `@startchart`）请直接照上游文档写：`bar` / `line` /
`area` / `scatter`、`stackMode grouped|stacked`、`v2-axis` 副轴、`annotation`、
`orientation horizontal` 横向、`ticks [0:"差"]` 自定义刻度、`spacing N`、
`pie`（含 `donut`）与 `radar`（`a-axis` / `r-axis`）。

## 构建与运行

需要 Rust 工具链（`x86_64-pc-windows-gnu` 亦可，不需要 Visual Studio）。

> **公式引擎用本仓库的 fork**：`Cargo.toml` 里有一段 `[patch.crates-io]` 指向
> `../katex-native`（见下节「公式引擎的依赖修整」）。签出时把它和本仓库放在同一级目录：
>
> ```powershell
> git clone https://github.com/coma409/katex-native ../katex-native
> ```
>
> 不想用 fork 就把 `[patch.crates-io]` 那三行删掉，会退回 crates.io 的 `katex-native 0.1.1`
> （代价：`katex-rs` 退回 0.3、`\reflectbox`/`\mapsfrom` 不可用、多编一份 `usvg 0.45`）。

```powershell
cargo build --release                      # 产出 target\release\md-app.exe
cargo run -p md-app -- 笔记.md              # 直接打开一个文件
cargo run -p md-app                        # 空状态启动
cargo test --workspace                     # 156 项测试
```

`md-app.exe` 约 42 MB，双击即用，绿色单文件。

### 公式引擎的依赖修整

上游 `katex-native 0.1.1` 把依赖钉在 `katex-rs 0.3` 与 `resvg 0.45`，带来两个问题：
`katex-rs 0.4`（补了 `\reflectbox` / `\mathreflectbox` / `\mapsfrom`）用不上；
项目里会同时编进 `usvg 0.45` 与 `0.51` 两份 SVG 栈。

fork（`coma409/katex-native`，提交 `f0d8a2b`）做了这些改动：

- `katex-rs` → `0.4`，`resvg` → `0.51`；
- `resvg 0.51` 把字体从 `Options` 挪到 `Resolvers::font`：`svg_options()` 现在只返回默认
  `usvg::Options`，字体库移到新的 `usvg_resolvers()`（`FontdbResolver` + 只装 KaTeX 字体的
  `fontdb`，每个字面仍按真实 style/weight 注册）；
- `raster` 特性额外打开 resvg 的 `fontdb`（usvg 0.51 把这个重导出放在该特性后面）；
- 示例改成 `usvg::Tree::from_str(&svg, options, &resolvers)`；
- `tests/katex/layouts.txt` 重新生成：KaTeX 的 128 个截图用例里有 6 个版式变了
  （Align / LineBreak / Mapsfrom / Phase / Reflectbox / Sqrt），其中 3 个是「新支持的命令
  不再报错、改为正常排版」。

升级后项目侧的实测变化：`usvg` 只剩一份；公式命令覆盖 700/724 → **703/724**；
`cargo test --workspace` 仍 156 项全过、零告警。


## 架构

三个 crate，界面层不依赖任何 Web 技术：

```
crates/
├── md-core/      渲染内核（无 GUI 依赖，可单独复用）
│   ├── markdown.rs   comrak → 自有 AST（含源码行号）
│   ├── ast.rs        Block / Inline 模型 + 内容指纹
│   ├── mathimg.rs    TeX → 位图 / SVG
│   ├── diagram.rs    Mermaid / PlantUML / XY 图表 → SVG → 位图
│   ├── chart/        自研 XY 图表内核：Mermaid 方言 → 模型 → 刻度 → 布局 → SVG
│   ├── image.rs      base64 `data:` URI → 位图
│   ├── highlight.rs  syntect → 逐段彩色文本 / 内联样式 HTML
│   ├── html.rs       自包含 HTML 导出
│   ├── search.rs     查找替换（字面量 / 正则 / 全字 / 大小写）
│   ├── doc.rs        文档模型与文件读写
│   └── theme.rs      颜色字号（预览与导出共用）
├── md-app/       原生 GUI（eframe/egui）
│   ├── app.rs        菜单、标签栏、分栏、动作分发
│   ├── preview.rs    自绘预览：虚拟化、行内排版、表格、代码、公式、图表、图片
│   ├── assets.rs     位图资源缓存：公式/图片工作线程池 + LRU + egui 纹理
│   ├── editor.rs     源码编辑区（含命中高亮、按字符跳转）
│   ├── dialogs.rs    查找/替换面板与结果列表
│   ├── fonts.rs      中文与粗体字体装载
│   └── selftest.rs   命令行与自检开关
└── md-cli/       无头转换工具（批量导出与自动化验收）
```

依赖全部为纯 Rust（无 C/C++ 构建步骤）：`comrak`、`katex-native`（fork，见上）、`mermaid-svg`、
`plantuml-core`、`rustybuzz`、`syntect`、`resvg`、`image`、`regex`、`base64`、`eframe`、`rfd`。

## 命令行工具

```powershell
md-cli convert 笔记.md -o 笔记.html            # 导出自包含 HTML
md-cli math "\int_0^1 x^2\,dx" --display -o f.svg
md-cli diagram mermaid 图.mmd -o 图.png --scale 2
md-cli diagram plantuml 图.puml -o 图.svg
md-cli diagram chart 图.xychart -o 图.png      # XY 图表（Mermaid 方言走自研，PlantUML 写法走 plantuml-core）
```

## 自检开关（开发用）

界面行为光靠肉眼很难判断，所以程序自带几条可复现的验证入口：

```powershell
md-app 笔记.md --screenshot out.png          # 稳定后自己截自己的画面再退出
md-app 笔记.md --scroll 8600 --screenshot o.png   # 截预览滚到 8600px 处
md-app 笔记.md --profile 40 perf.csv         # 逐帧记录耗时
md-app 笔记.md --find 关键词 --find-hit 3     # 打开查找并跳到第 3 处
md-app 笔记.md --trace-scroll trace.csv      # 逐帧记录两侧滚动状态
md-app 笔记.md --sim-edit 20                 # 第 20 帧插入一段文字（验证不跳屏）
```

截图不依赖窗口层级（走 egui 自己的截图通道），可在无人值守下跑。

## 已知限制

1. **预览不是 WYSIWYG**：右边是渲染结果，左边始终是源码，与 Typora 不同。
2. **编辑器是单块文本**（egui `TextEdit`），不是分块虚拟化编辑器；超大文件首帧要
   0.5 s 左右排版，之后正常。
3. **网络图片不加载**：`http(s)` 图片显示占位与链接，不发起请求。
4. `mermaid-svg` / `plantuml-core` 是纯 Rust 重实现，极冷门语法不支持时显示错误块（含源码），不崩溃。
5. Mermaid / PlantUML 的流程图、时序图等**同步**渲染（尺寸无法预知）；**所有 XY 图表**
   （两种引擎都算得出精确尺寸）**异步**光栅化：先按排版尺寸占位，位图回来后不改块高。
   公式与图片也是异步的。
6. 自研图表内核只做 **Mermaid 方言**：`area` / `scatter` / `stackMode` / `annotation` /
   `v2-axis` / `orientation` / `pie` / `radar` / `ticks` 这些 PlantUML 写法会明确提示
   「请放进 `plantuml` 围栏」（由 plantuml-core 渲染），不会两种引擎同时"尽力猜"。
   函数采样只支持一元表达式（`+ - * / ^`、括号、`sin/cos/tan/sqrt/abs/exp/ln/log/floor/ceil/round`）。
7. `plantuml-core` 0.6 的 chart 语法有少数细节与上游文档不同：`r-axis` 不认 `circle`、
   `pie` 的选项（`donut` / `labels` / `percent`）要写在 `pie` 那一行（写在列表项之后会报错）、
   同一张图的序列必须统一用索引式或统一用坐标对。这些都已写进 `assets/samples/demo.md` 的样例。
8. 行内 HTML（`<br>`、`<kbd>` 等）只保留文字，`<br>` 转成换行，不复刻全部样式。
9. 超宽的单行内容（超长公式、超长代码行）不折断。
10. **公式的 HTML 专属命令做「降级渲染」**：`katex-rs`（fork 里已升到 0.4）会把
    `\htmlId` / `\htmlClass` / `\htmlStyle` / `\href` / `\url` / `\includegraphics` 的命令名
    当文字画出来，`\tag` 则被静默丢弃。`md-core::texfix` 在送进引擎前改写：
    这些命令只保留内容（`\htmlStyle` 的 `color:` 会转成 `\textcolor`），`\url` 转成等宽的
    `\texttt`（URL 里的 `_ # % &` 会转义），`\includegraphics` 留 1em 见方的不可见占位，
    `\tag` 交给引擎画（行内公式仍会报错——与上游 KaTeX 一致）。
    `\newcommand` / `\renewcommand` 一律改写成等价的 `\def` 形式（引擎对这两种命令的
    零参/带参形式支持不全）。
11. **比上游多做的降级**（这几条 KaTeX 0.19.1 的 `src/` 里根本没有实现，我们让它们出图）：

    | 写法 | 处理 | 说明 |
    |---|---|---|
    | `\par` | 换成词间空格 | TeX 的段落分隔，公式里没有段落 |
    | `\makeatletter` / `\makeatother` | 吞掉 | 只影响宏名里 `@` 的类别，与渲染无关 |
    | `\cline{a-b}` | 换成 `\hline` | 位置对、跨度按整行近似 |
    | `\multicolumn{n}{对齐}{内容}` | 只留 `{内容}` | 原生排版没有跨列单元格 |
    | `\html{…}` | 去掉标签留文字 | 上游只有 `\htmlId`/`\htmlClass`/`\htmlStyle`/`\htmlData` |
    | `\htmlData{…}{…}` | 只留内容 | 上游有，之前漏在规则外 |

12. 与上游 KaTeX 一样**不支持**：`\sideset`、`\label`、`\eqnarray`、`\cancelto`、`\resizebox`、
    `\mbox`、`\overarc`、`\definecolor`；`\ce` / `\pu` 属 mhchem 扩展包，需额外实现。

## License

MIT
