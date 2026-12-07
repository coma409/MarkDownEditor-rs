# Rust Markdown 编辑器（MarkDownEditor_Demo · Rust 重写版）

一个左右分栏的 Markdown 编辑器：左边写、右边**原生实时预览**，可导出**自包含 HTML**。
本仓库原本是 `Vue 3 + TypeScript + Vite 5 + Electron` 的练习项目，现已**整体重写为纯 Rust**：

- **零 WebView**（不再有 Chromium / Electron）
- **零 JavaScript / 零 TypeScript / 零 Node**（没有 `package.json`、没有 `node_modules`）
- **零 Java**（旧版渲染 PlantUML 需要 `java -jar plantuml.jar` + Graphviz `dot.exe`，现在都不再需要）

界面由 `egui`/`eframe` 直接绘制，预览不是"生成 HTML 给浏览器看"，而是把解析结果**用 Rust 自绘**成控件。

## 快速开始

环境要求（本机用 Chocolatey 统一管理）：

```powershell
choco install rust mingw -y
```

构建与运行：

```powershell
cargo build --release            # 产出 target\release\md-app.exe
cargo run -p md-app -- assets/samples/demo.md
cargo run -p md-app              # 不带参数：打开空白标签
cargo test --workspace           # 40 个单测
```

自检截图（自动化验收用，不依赖窗口是否在最前，截完自动退出）：

```powershell
md-app.exe 某文件.md --screenshot out.png
```

无头转换（批量导出 / 自动化验收）：

```powershell
cargo run -p md-cli -- convert assets/samples/demo.md -o demo.html
cargo run -p md-cli -- math "\int_0^1 x^2\,dx" --display --px 20 -o formula.svg
cargo run -p md-cli -- diagram mermaid 图.mmd -o 图.png --scale 2
cargo run -p md-cli -- diagram plantuml 图.puml -o 图.svg
```

## 性能（大文件）

预览不是"每帧重排整篇"，而是**虚拟化 + 渐进测量**：

* 每帧只排版并绘制**视口附近**的块；
* 其余块先用估算高度撑起滚动条，再按每帧 8 ms 的预算在后台逐步测准（首屏不受影响）；
* 测量让视口上方高度变化时自动补偿滚动位置，画面不跳；
* 公式在测量阶段只算排版尺寸、不生成位图，避免重复光栅化。

实测（`EIT.md`，1.4 M 字符 / 48 567 行 / 18 462 个块，release 版）：

| 场景 | 改前 | 改后 |
|---|---|---|
| 滚动时每帧耗时 | **428 ms**（约 2.3 fps） | **约 2 ms**（≈500 fps 余量） |
| 其中预览耗时 | 428 ms | 0.5 ms |
| 打开文件首帧 | — | 0.6 s（整篇解析 + 编辑器首次排版） |
| 后台测准整篇 | — | 约 1.5 s（分摊在多帧里，界面全程可操作） |

自带帧耗时自检，可复现：

```powershell
md-app.exe 大文件.md --profile 200 "%TEMP%\frame.csv"   # 输出每帧 total/editor/preview 耗时
md-app.exe 大文件.md --scroll 12000 --screenshot "%TEMP%\shot.png"   # 滚到 12000px 再自截，验证深处渲染
```

## 编辑时的滚动稳定性（"敲字整窗乱滚"的根因与修复）

修改源码时窗口会自己滚动，根因有三条，都已修掉：

1. **每次重新解析都整篇重置预览高度缓存。** 旧实现 `LayoutCache::reset` 把所有块的高度
   全部退回"估算值"并标记未测量，1.8 万块的文档等于把滚动范围重新洗牌，右半边的画面
   自然整体漂移。现在改成**增量重建**（`LayoutCache::rebase`）：用每块的
   `Block::fingerprint()` 比对，公共前缀/后缀沿用旧的测量结果，只有真正改动的那几块
   重新估算。
2. **滚动同步把"测量导致的高度变化"当成了用户在滚动。** 预览的 `max_offset` 一变，
   同步就按比例去推编辑区。现在只有"用户真的滚动"才联动：预览最大滚动量发生变化的帧
   一律不算用户操作（`preview_relayout` 判定），并且重新解析后 8 帧内**只允许
   编辑区 → 预览单向联动**。
3. 重新解析时 `revision` 自增 + `layout.invalidate()` 被写了两遍（无谓地把缓存作废两次）。

实测（`EIT.md`，1.4 M 字符 / 18 462 块，滚到 12 000 px 处，第 150 帧模拟一次编辑）：

| | 编辑后预览画面 | 编辑区滚动位置 |
|---|---|---|
| 修复前（整篇重置，A/B 开关对照） | 顶部块 **239 → 230**，偏移跳动 **352.7 px** | 不变 |
| 修复后 | 顶部块 **239 → 239**，偏移 11638.8 → 11631.2（**7.6 px**） | 不变 |

自检命令（程序自己模拟敲字并逐帧记录）：

```powershell
md-app.exe EIT.md --scroll 12000 --sim-edit 150 --trace-scroll "%TEMP%\trace.csv" --profile 260
# trace.csv 列：frame,editor,editor_max,preview,hold,preview_first_block
# preview_first_block 是"预览视口顶部的块序号"——它稳不稳，就是画面稳不稳
```

## 查找结果跳转（双击定位）

查找窗口下半部分是**结果列表**：每条显示行号与所在行的上下文，命中的片段单独着色。

* **双击某条结果**：编辑区滚到该处、匹配文本选中、焦点交给编辑区（可以直接接着改）；
* **单击**也会跳转，但不抢焦点，方便连着点几条对比；
* `上一个 / 下一个` 跳转时结果列表自动跟随（当前条保持在列表视口中部）；
* 列表用 `show_rows` 虚拟化：在 1.4 M 字符的 `EIT.md` 里搜「的」有 **49 107** 处命中，
  列表照常流畅滚动（只绘制可见行）。

跳转的实现要点（踩过的坑都写在代码注释里）：

1. 用 `TextEdit` 已经排好的 galley 查该字符的光标矩形，**不重新排版**整篇文本；
2. 目标偏移由我们自己算（`光标 y - 视口高 × 0.35`），下一帧用
   `ScrollArea::vertical_scroll_offset` 精确赋值；
3. **不走 `ui.scroll_to_rect`**：它会与 `TextEdit` 自己的"保持光标可见"逻辑互相覆盖，
   实测表现为"跳过去又被一点点拉回来"；
4. 跳转后 4 帧内**压住滚动同步**（只允许"编辑区 → 预览"，不许反向），否则预览会按比例
   把编辑区拉回原处。

自检（程序自己跑一次查找并跳到第 N 条，截图 + 写状态文件）：

```powershell
md-app.exe 笔记.md --find 关键词 --find-hit 4 --screenshot "%TEMP%\jump.png"
# 同目录会生成 jump.txt，里面记录 editor_scroll / find_line 等，便于回归比对
```

## 跳转后不回滚（双击查找结果 → 关掉面板，视图不许动）

第一版双击结果能跳到位，但点「关闭」后视图会自己弹回原处。逐帧追踪抓到了真凶：
关闭面板会让左右两侧宽度变化一次 → 预览整片重排 → **"视口顶部是哪个块"变了** →
这段变化被当成"用户在滚预览"，于是反向联动把编辑区拽到预览那一行（`EIT` 切片上实测
编辑区从 40004.8 弹到 42195.0，跳了 2190 px）。

修法两条，都在"不要拿布局变化当用户操作"这件事上：

1. **联动必须有真实输入**：只有当本帧存在滚轮/拖动/按键（`egui::InputState`）时，
   "滚动量变了 + 顶部行号变了"才算用户滚动；重排导致的块位移一律不算。
2. **面板开关算一次重排事件**：`show_find` 翻转的当帧清掉待执行的联动目标并压住 6 帧，
   让重排把滚动量抹平之后再恢复正常联动。

修完的实测（同一份 3000 行切片，第 45 帧关面板）：

| | 编辑区偏移 | 预览顶部块 | 反向强制 |
|---|---|---|---|
| 修前 | 40004.8 → **42195.0**（跳 2190 px） | 614 → 829 | 触发 |
| 修后 | 39621.2 → **39621.2**（不动） | 783 → 782（重排正常抖动） | 不触发 |

同时确认双向联动没被这条限制削弱：滚预览到第 1334 行 → 编辑区顶部行号 **1311**
（= 预览顶部块起始行）；滚编辑区到第 1334 行 → 预览停在第 **1367** 行那块。

## 同步滚动：按行号锚定（对齐 VNote 的实现路径）

旧实现是**按滚动比例**联动，代码块/表格/公式高度不均匀时误差会累积，滚到文档后面就跑偏。
现在改成 VNote 的做法（`markdownviewwindow2.cpp` 的 `syncEditorPositionToPreview`，
以及 `nodelinemapper.js` 的 `getViewYOfLine` / `data-source-line`）：

1. **解析时记下每个块的源码起始行**（`md_core::parse_with_lines`，用 comrak 的 `sourcepos`）。
2. **编辑区报出"视口顶部行号"**：按 galley 显示了行的 `ends_with_newline` 数出逻辑行
   （折行的长句不会数错），见 `editor::top_visible_line`。
3. **预览按行号落位**：`LayoutCache::y_of_line` 二分出"起始行 ≤ 目标行"的最后一个块，
   取它的 y 作为滚动目标；反向则取"预览顶部块的起始行"让编辑区滚到那一行。
4. 防回环不靠"静音若干帧"的计时猜测，而是看**本帧谁被程序化强制了**：被强制的一侧
   一律不算"用户滚动"，所以联动只发生一次，不会来回推。

实测（`EIT.md` 前 3000 行切片，release）：

| 操作 | 结果 |
|---|---|
| 用户滚预览到第 1334 行 | 预览顶部块 = 第 1311 行 → **编辑区顶部行号 = 1311**（精确一致） |
| 用户滚编辑区到第 1334 行 | 编辑区顶部 1393 → 预览顶部块起始行 1367（含 1393 的那一块） |

顺带修掉一个隐蔽的体验问题：eframe 默认会把 egui 内存（含每个 `ScrollArea` 的偏移）
持久化到 `%APPDATA%\rust-markdown-editor`，于是**打开新文档会停在上次那篇的滚动位置**。
现在关掉内存持久化（窗口尺寸仍持久化）。

自检命令：

```powershell
md-app.exe 大文件.md --sim-user-editor 1334 --trace-scroll "%TEMP%\sync.csv" --profile 20
md-app.exe 大文件.md --sim-user-preview 1334 --trace-scroll "%TEMP%\sync.csv" --profile 20
# trace 列：frame,editor,editor_max,preview,forced_preview,preview_first_block,
#           editor_top_line,preview_block_line,forced_editor,...
```

## 查找 / 替换：对齐 VNote 的能力面

VNote 的 `FindAndReplaceWidget2` 有一整套查找选项与编辑器内高亮，这里补齐了同一组能力：

| VNote 的能力（出处） | 本项目的落地 |
|---|---|
| `CaseSensitive` / `WholeWordOnly` / 正则三个选项（`findoptions.h`） | 查找面板里三个复选框；`md_core::search::SearchOptions` 落地。全字匹配在 Rust 正则没有 lookaround 的前提下改成"命中后检查前后字符"，对 CJK 同样可靠 |
| `replaceAndFind`（替换并继续找） | 「替换并查找」按钮：替换后自动跳到下一处 |
| `open(text)`：打开时带入选中文本 | 打开查找面板时用编辑区**当前选中的文字**预填 |
| `setFindTextNoMatch`：无匹配时输入框标红 | 面板里显示红字「没有找到匹配项」 |
| `VTextEdit` 的 `SearchConfig`：编辑器内高亮全部命中 | 自定义 `layouter` 上底色：**当前命中琥珀色、其余浅黄**。字符→字节换算用一次线性扫描（`editor::byte_ranges`），避免上万处命中时的 O(n²) |
| 结果列表可点击跳转 | 结果列表显示行号 + 上下文，双击跳转并选中（见上节） |

高亮有上限：命中超过 400 处、或正文超过 40 万字符时不装自定义 layouter（否则每帧都要
重建 LayoutJob），此时只靠结果列表定位。`EIT.md` 里搜「的」有 4.9 万处命中，帧耗时仍在
**1 ms 上下**（自检 `--find 的 --profile 30`）。

面板形态也跟 VNote 一致：查找栏**停靠在窗口最底部**（占满整个宽度，一行能看全上下文），
不是浮窗——浮窗会被应用自己的面板盖住（本应用的界面是从 `App::ui` 的根 Ui 用 Panel
铺出来的，浮窗图层顺序不可靠）；也不放右侧，那样会把编辑/预览挤窄、连命中所在行的
上下文都显示不全。面板可拖动上边缘调高度。

## 公式渲染：借鉴 VNote 的做法

读 VNote（`vnotex/vnote`，Qt/C++）的源码后，照做了它处理"重内容"的两条思路：

| VNote 的做法（出处） | 本项目的落地 |
|---|---|
| 预览渲染**不在 GUI 线程做**，结果异步回填（`src/widgets/editors/previewhelper.h`：`PreviewItem` + 完成信号） | 公式光栅化丢给工作线程池（`crates/md-app/src/assets.rs` 的 `Pool`），UI 线程只投任务、收结果 |
| **占位尺寸先定**，结果回来再换真图，避免文档重排（`MathBlockPreviewData::m_baseLogicalSize`、`m_previousInplacePreviewMathBlockSize`） | 占位尺寸取自 KaTeX 排版结果（只排版、不光栅化），**精确到像素**，结果回来布局零跳动 |
| **LRU 缓存**渲染结果（`LruCache<QString, GraphPreviewData> m_codeBlockCache`） | 纹理缓存按插入顺序淘汰：公式 320 张、图表 48 张、图片 64 张 |
| **可见优先**调度（`src/widgets/editors/previewdispatchplanner.cpp`：`visibleFirst`） | 早已如此：测量/绘制都只处理视口附近的块 |
| 请求侧 + 发布侧**双端防抖**（`previewhelper.h` 里的 `m_codeBlockTimer` 与 `m_codeBlockPublishTimer`，注释写明"每次发布都是一次全文重排"） | 输入侧 350 ms 防抖；发布侧不需要（我们的布局是按块增量的，不像 QTextDocument 要整篇重排） |

效果（`KATEX公式编辑器符号汇总.md`，release 版，滚到公式密集处）：

| | 改前（同步渲染） | 改后（异步 + 占位） |
|---|---|---|
| 公式密集屏首次出现时的最大帧 | **143 ~ 192 ms** | **15.6 ~ 23.7 ms** |
| 同处最大整帧耗时 | 165 ~ 215 ms | 38 ~ 46 ms |
| 稳定后每帧预览耗时 | 0.2 ~ 1.3 ms | 0.4 ~ 1.3 ms |

**没有照搬的部分**：VNote 的编辑器本身是 Qt 的 `QTextEdit`/`QPlainTextEdit`，分块惰性排版
由 Qt 免费提供；我们的编辑器是 egui 的 `TextEdit`（整篇一个 LayoutJob）。要做到同等效果
得自己写一套分块虚拟化编辑器（光标跨块移动、选区、输入法组合、撤销栈都要自己实现），
收益只在大文件首帧和编辑时延上，代价与风险都不小，暂不做。
图表（mermaid / plantuml）仍是同步渲染：它们的尺寸在渲染前无法得知，异步会改动块高、
引起滚动位移，权衡后保留同步（并在 LRU 里兜住重复渲染）。

## 内嵌图片（`data:` URI 里的 base64）

Typora / VNote 这类编辑器常把图片直接以 `data:image/png;base64,…` 写进 Markdown。
旧版 Electron 靠浏览器 `<img>` 就显示了；原生渲染得自己解码，所以做了三件事：

1. **自己解析 data URI**（`md_core::image`）：拆 `data:[mime][;base64],` 头、解 base64
   （容忍被折行的长串）、读图片头拿尺寸，再整理解码成 RGBA。
2. **块级图片**：整段只有一张图时提升为 `Block::Image`（`markdown::only_image`），
   按内容宽度等比缩放；图片在当前宽度下画满一行，窄窗口也不会溢出。
3. **解码放工作线程 + 占位精确**：一张 base64 截图解码要几十毫秒，放 UI 线程滚动会一顿一顿。
   首次请求先读图片头拿到**真实尺寸**做占位框（所以结果回来布局不跳），完整解码交给
   `md-app` 的图片线程池，结果按内容指纹进 LRU（64 张）。
   超过 2048 像素的大图在解码时降采样**只为省显存**，显示尺寸仍按原始像素算。

实测（`计算机图形学笔记.md`，2.9 MB / 25 张内嵌 PNG，最大一张 770 KB base64）：

| 指标 | 结果 |
|---|---|
| 首帧 | 468 ms（其中编辑器首次排版 467 ms，与图片无关） |
| 之后中位整帧 | **1.09 ms**，预览 0.9 ms |
| 图片逐张解码 | 在工作线程，滚动时不再占用 UI 帧 |

导出 HTML 时 data URI 原样保留，所以导出的文件依旧**自包含**（这篇 4.1 MB 的 HTML 里 25 张图
全在内，无外部依赖）。

## 公式里的中文（CJK）

`katex-native` 自带的光栅化只注册了 KaTeX 那 20 个字体文件，而这些字体没有汉字字形，
`$\text{速度} = \frac{\Delta s}{\Delta t}$` 会排出空白。这里改成用自己的字体库
（KaTeX 字体 + 系统字体，`usvg` 0.50 支持**逐字形回退**），汉字由微软雅黑等字体补上。

## 旧 → 新：技术栈对照

| 旧实现（JS/Java） | 新实现（纯 Rust） | 说明 |
|---|---|---|
| Vue 3 + Vuex + vue-router | `egui` 0.38 立即模式 GUI | 标签页、菜单、查找替换窗口全部原生控件 |
| TypeScript + Vite 5 构建 | `cargo` | 无打包器、无开发服务器 |
| Electron 主进程/渲染进程 + IPC | `eframe` 单进程 | 文件对话框用 `rfd`，不再有 IPC 通道 |
| marked（Markdown） | `comrak` 1.3 | GFM：表格、任务列表、删除线、自动链接 |
| KaTeX + auto-render（数学） | `katex-rs` 0.4 + `katex-native` 0.1 | KaTeX 的 Rust 实现：先排版，再光栅化 / 出 SVG |
| mermaid.js（图表） | `mermaid-svg` 0.8 | 纯 Rust，23 种图 → SVG |
| PlantUML + Java + Graphviz | `plantuml-core` 0.6 | 纯 Rust 渲染核心，`render()` 直接给 SVG |
| prismjs（高亮） | `syntect` 5 | `regex-fancy` 后端，不含 C 依赖 |
| DOMPurify（净化） | 不需要 | 预览是自绘、导出是受控生成，无注入面 |
| — | `resvg` / `tiny-skia` | 把图表 SVG 光栅化成纹理喂给 egui |

## 功能

- 多标签页：新建、切换、双击标题重命名、关闭（`×`）
- **启动不预建空白标签**：没有文件参数时停在空状态（提示 `Ctrl+N` 新建 / `Ctrl+O` 打开），
  新建的默认名从 `Untitled1` 起
- 编辑区（左侧白底）**随窗口尺寸伸缩**：按当前可用高度换算行数，窗口放大不变形、
  不留下灰底，窗口缩小时也不会多出无谓的纵向滚动
- 左右分栏（可拖动分隔条）＋ **滚动同步**（按源码行号锚定，见下节）
- 实时预览：标题、段落、加粗/斜体/删除线、行内代码、链接（可点击）、引用、有序/无序/任务列表、GFM 表格、代码块高亮、图片、行内与行间公式、Mermaid、PlantUML
- **自动渲染开关**（`Alt+Enter`）；关闭后按 `Ctrl+R` 手动渲染
- 文件：打开（多选）、保存、另存为（`.md` 或 `.html`）、全部保存、**导出 HTML**
- 查找 / 替换：忽略大小写（与旧版 `RegExp(..., 'gi')` 一致）、可选正则、`i/n` 计数、全部替换；
  **结果列表**逐条显示行号 + 上下文（命中片段高亮），**双击某条即滚到该处并选中**
- 中文字体：自动挂载系统 CJK 字体（微软雅黑 → 黑体 → 等线 → 宋体），并额外挂粗体字面，`**加粗**` 是真粗体

## 键盘快捷键

| 快捷键 | 功能 |
|---|---|
| `Ctrl+N` / `Ctrl+O` | 新建标签 / 打开文件 |
| `Ctrl+S` / `Ctrl+Shift+S` | 保存 / 另存为 |
| `Ctrl+F` / `Ctrl+H` | 查找 / 替换（结果列表里**双击**某条 → 跳到该处） |
| `Ctrl+R` | 立即重新渲染 |
| `Ctrl+W` | 关闭当前标签 |
| `Alt+Enter` | 切换自动渲染 |

## 目录结构

```
Cargo.toml                 # workspace
crates/
  md-core/                 # 渲染内核（无 UI，可单测）
    src/ast.rs             # 文档模型：Block / Inline
    src/markdown.rs        # comrak → Block（含 $…$ / $$…$$ 数学）
    src/mathimg.rs         # katex-rs 排版 → 位图 / SVG
    src/diagram.rs         # mermaid-svg / plantuml-core → SVG → 位图
    src/highlight.rs       # syntect 高亮（逐行彩色片段 + 内联样式 HTML）
    src/html.rs            # 自包含 HTML 导出（内嵌 KaTeX 字体 base64）
    src/search.rs          # 查找/替换（字节↔字符偏移工具）
    src/doc.rs             # 文档模型与文件读写
    src/theme.rs           # 预览主题（颜色/字号）
  md-app/                  # egui 原生 GUI
    src/app.rs             # 菜单、标签栏、分栏、查找替换、文件 IO
    src/editor.rs          # 编辑区（TextEdit + 滚动同步 + 选区定位）
    src/preview.rs         # 自绘预览渲染器
    src/assets.rs          # 公式/图表/图片 → egui 纹理缓存
    src/fonts.rs           # 中文字体与粗体字面安装
    src/dialogs.rs         # 查找/替换窗口
  md-cli/                  # 无头转换 CLI（验收 & 批量导出）
assets/samples/demo.md     # 覆盖全部渲染能力的样例
```

## 与旧版的已知差异

1. **预览观感不同**：浏览器排版换成了 egui 自绘，行距、表格样式、代码块折行都按原生规则重做。代码块按预览宽度**折行**（浏览器里是横向滚动）。
2. **不加载网络图片**：预览里只显示占位提示与"打开链接"（旧版由浏览器直接加载）。本地相对路径图片正常显示。
3. **冷门语法覆盖**：`plantuml-core` / `mermaid-svg` 是纯 Rust 重实现，极冷门语句可能不支持；不支持时预览显示**红色错误块**（含原始源码），不会崩溃。旧版对 PlantUML 是"官方 Java 实现"，覆盖最全。
4. **原始 HTML 块**：预览中按代码块展示（不自绘任意 HTML），导出时原样保留。
5. **滚动同步**是比例联动（与旧版同一算法），不是按源码行对齐。

## 渲染细节约定（原生排版与浏览器的差别）

- **表格**：手绘等宽网格 —— 列宽严格均分、同一行等高、单元格内容垂直居中。
- **行内公式**：按**基线**与文字对齐（公式的基线取自 KaTeX 排版结果），段落整体参与折行；
  行内出现公式时该段落改为自绘排版，因此不可整段拖选（纯文字段落仍可选中复制）。
- **空内容公式**：`$\left. \right.$` 这类"看不见的分隔符"排出来是空白，属正常结果，不报错。
- **HTML 实体**：公式里的 `$&vert;$`、`&times;` 等会先解码成 `|`、`\times` 再交给 KaTeX
  （浏览器以前是靠 DOM 帮忙解码的）。
- **行内 HTML**：`<br>` 变成真正的换行；`<kbd>`、`<sup>`、`<span style=…>` 等标签被丢弃、只留文字
  （旧版交给浏览器解释，原生渲染不追求等价复刻，仅保证"不把标签当代码显示"）。
- **原始 HTML 块**：剥掉标签后按普通段落显示，纯标签块直接跳过；导出 HTML 时原样保留。

## 旧实现归档

重写前的 Vue/Electron 版本完整保留在 git 里：

```powershell
git checkout legacy-vue-electron     # 查看旧实现（tag）
```
