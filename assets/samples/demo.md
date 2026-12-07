# Markdown 编辑器 · 渲染能力样例

这份文件用于验证 Rust 重写后的渲染内核：**Markdown 结构、代码高亮、数学公式、Mermaid、PlantUML** 是否能全部正确呈现。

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

## 七、中文排版

中文段落应当正常显示，不出现方块字符。英文混排 Rust / KaTeX / Mermaid 应当对齐，标点「引号」、全角逗号，以及 1 + 1 = 2 这种半角混排都要正常。

行尾注释：以上内容覆盖了旧版全部渲染路径。
