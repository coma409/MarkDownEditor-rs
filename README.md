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

- 自包含 HTML：公式内联 SVG、代码内联着色、Mermaid/PlantUML 内联 SVG、
  KaTeX 字体以 base64 内嵌，单文件即可分享

**性能**

大文件按块虚拟化，只排版和绘制视口附近的块；公式与图片在后台线程解码，
占位尺寸取自排版结果/图片头，结果回来布局不跳。

实测 `1.4 MB / 4.8 万行 / 18 462 块` 的笔记：

| 指标 | 结果 |
|---|---|
| 滚动时每帧 | ≈ 2 ms（改造前 428 ms） |
| 首帧 | 0.59 s（编辑器首次排版整篇文本） |
| 公式密集屏（异步前/后） | 143 – 192 ms → 15.6 – 23.7 ms |
| 25 张内嵌 base64 图片（2.9 MB 笔记） | 首帧 468 ms，之后中位 1.09 ms |

## 构建与运行

需要 Rust 工具链（`x86_64-pc-windows-gnu` 亦可，不需要 Visual Studio）。

```powershell
cargo build --release                      # 产出 target\release\md-app.exe
cargo run -p md-app -- 笔记.md              # 直接打开一个文件
cargo run -p md-app                        # 空状态启动
cargo test --workspace                     # 86 项测试
```

`md-app.exe` 约 42 MB，双击即用，绿色单文件。

## 架构

三个 crate，界面层不依赖任何 Web 技术：

```
crates/
├── md-core/      渲染内核（无 GUI 依赖，可单独复用）
│   ├── markdown.rs   comrak → 自有 AST（含源码行号）
│   ├── ast.rs        Block / Inline 模型 + 内容指纹
│   ├── mathimg.rs    TeX → 位图 / SVG
│   ├── diagram.rs    Mermaid / PlantUML → SVG → 位图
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

依赖全部为纯 Rust（无 C/C++ 构建步骤）：`comrak`、`katex-native`、`mermaid-svg`、
`plantuml-core`、`syntect`、`resvg`、`image`、`regex`、`base64`、`eframe`、`rfd`。

## 命令行工具

```powershell
md-cli convert 笔记.md -o 笔记.html            # 导出自包含 HTML
md-cli math "\int_0^1 x^2\,dx" --display -o f.svg
md-cli diagram mermaid 图.mmd -o 图.png --scale 2
md-cli diagram plantuml 图.puml -o 图.svg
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
5. 图表（Mermaid/PlantUML）**同步**渲染（尺寸无法预知，异步会引起布局跳动）；
   公式与图片是异步的。
6. 行内 HTML（`<br>`、`<kbd>` 等）只保留文字，`<br>` 转成换行，不复刻全部样式。
7. 超宽的单行内容（超长公式、超长代码行）不折断。

## License

MIT
