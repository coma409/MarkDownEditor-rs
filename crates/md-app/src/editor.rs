//! 编辑区：多行纯文本编辑器（对应旧版左半边 `<textarea>`）。

use eframe::egui;

pub struct EditorOutput {
    /// 当前滚动位置
    pub offset: f32,
    /// 最大可滚动距离
    pub max_offset: f32,
    /// 本帧内容是否被修改
    pub changed: bool,
    /// 若本帧处理了"跳到某字符"的请求，这里是算好的目标滚动偏移（下一帧据此精确落位）
    pub jump_offset: Option<f32>,
    /// 视口顶部那一行的行号（1-based）——源码 → 预览同步滚动就靠它
    pub top_line: usize,
    /// 若本帧处理了"跳到某行"的请求，这里是算好的目标滚动偏移
    pub line_jump_offset: Option<f32>,
}

/// 编辑器里的一处高亮（字符下标，和 egui 的 `CCursor` 一致）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Highlight {
    pub start: usize,
    pub end: usize,
    /// 是否是"当前命中"（用更醒目的底色，其余命中用浅黄）
    pub current: bool,
}

fn plain_format(font: &egui::FontId, ui: &egui::Ui) -> egui::TextFormat {
    egui::TextFormat {
        font_id: font.clone(),
        color: ui.visuals().text_color(),
        ..Default::default()
    }
}

/// 编辑器 galley 缓存。
///
/// 为什么需要它：egui 的 `TextEdit` 把**整篇文本**当一个 LayoutJob 交给字体引擎折行。
/// 3.57 MB / 4.86 万段的文件，宽度一变（拖窗口、拖分隔条、切浏览模式、切标签）就要
/// 整篇重排一次，实测 EIT **470-530 ms/次**（`--resize-at 60=1000x900` 第 60 帧）。
///
/// 这里按 `(文本版本, 高亮版本, 折行宽度)` 缓存 `Arc<Galley>`：
/// * 切标签 / 切模式回到同一宽度 → 直接命中（525 ms → 个位数）
/// * 拖动期间宽度在变，用 `frozen_wrap` 沿用旧宽度，画面先不动（松手后再真重排一次）
pub struct LayoutCache {
    inner: std::rc::Rc<std::cell::RefCell<CacheInner>>,
}

#[derive(Default)]
struct CacheInner {
    cached: Option<CachedGalley>,
    hits: u64,
    misses: u64,
}

struct CachedGalley {
    text_version: u64,
    highlight_version: u64,
    wrap: f32,
    galley: std::sync::Arc<egui::Galley>,
}

impl Clone for LayoutCache {
    fn clone(&self) -> Self {
        Self {
            inner: std::rc::Rc::clone(&self.inner),
        }
    }
}

impl Default for LayoutCache {
    fn default() -> Self {
        Self {
            inner: std::rc::Rc::new(std::cell::RefCell::new(CacheInner::default())),
        }
    }
}

impl LayoutCache {
    /// 缓存里是否已有可用 galley（自检用）。
    pub fn is_ready(&self) -> bool {
        self.inner.borrow().cached.is_some()
    }

    /// （命中次数, 未命中次数）。
    pub fn stats(&self) -> (u64, u64) {
        let inner = self.inner.borrow();
        (inner.hits, inner.misses)
    }

}

/// 字符范围 → 字节范围（一次线性扫描）。
///
/// 命中位置是字符下标（egui 的 `CCursor` 用它），而 `LayoutJob` 要按字节切片。
/// 先按字符位置把所有端点排好序，扫一遍文本逐个兑现，避免每个命中都 `chars().nth()`
/// 造成 O(n²)——这是"命中上万处时仍然不卡"的前提。
fn byte_ranges(text: &str, highlights: &[Highlight]) -> Vec<(usize, usize, bool)> {
    if highlights.is_empty() {
        return Vec::new();
    }
    // (字符位置, 是否起点, 是否当前命中)；同一位置先处理终点，相邻命中不会互相吞掉
    let mut marks: Vec<(usize, bool, bool)> = Vec::with_capacity(highlights.len() * 2);
    for hit in highlights.iter().filter(|hit| hit.end > hit.start) {
        marks.push((hit.start, true, hit.current));
        marks.push((hit.end, false, hit.current));
    }
    if marks.is_empty() {
        return Vec::new();
    }
    marks.sort_by_key(|(pos, is_start, _)| (*pos, !*is_start));

    let mut out: Vec<(usize, usize, bool)> = Vec::with_capacity(highlights.len());
    let mut open: Option<(usize, bool)> = None;
    let mut next = 0usize;
    let mut char_pos = 0usize;

    for (byte, _ch) in text.char_indices() {
        while next < marks.len() && marks[next].0 == char_pos {
            let (_, is_start, current) = marks[next];
            if is_start {
                open = Some((byte, current));
            } else if let Some((start_byte, current)) = open.take() {
                out.push((start_byte, byte, current));
            }
            next += 1;
        }
        char_pos += 1;
    }
    // 落尾：`end == 字符总数` 的终点在这里兑现
    let tail = text.len();
    while next < marks.len() {
        let (_, is_start, current) = marks[next];
        if is_start {
            open = Some((tail, current));
        } else if let Some((start_byte, current)) = open.take() {
            out.push((start_byte, tail, current));
        }
        next += 1;
    }
    out
}

/// 画编辑区并返回滚动/修改信息。
///
/// `jump_to_char` 是"跳到某个字符位置"的请求（查找结果跳转用）：用 `TextEdit` 已经排好的
/// galley 查出该字符的光标矩形，算出目标滚动偏移交给调用方在下一帧精确落位。
/// 不重排文本、也不走 `ui.scroll_to_rect`（那条路会与 TextEdit 自己的"保持光标可见"互相覆盖，
/// 表现为"跳过去又被拉回来"）。
///
/// `highlights` 是查找命中的高亮（参考 VNote `VTextEdit` 的 SearchConfig：命中处上底色，
/// 当前命中用另一种颜色）。现在**总是**装自定义 layouter——它同时负责 galley 缓存
/// （切标签/切模式不再整篇重排）与拖动期间的宽度冻结。
pub fn show(
    ui: &mut egui::Ui,
    text: &mut String,
    id: egui::Id,
    force_offset: Option<f32>,
    jump_to_char: Option<usize>,
    jump_to_line: Option<usize>,
    highlights: &[Highlight],
    layout: &LayoutCache,
    text_version: u64,
    highlight_version: u64,
    // 拖动/缩放期间为 true：宽度变了也不重排，直接给上一份 galley
    freeze: bool,
) -> EditorOutput {
    let mut area = egui::ScrollArea::vertical()
        .id_salt(id.with("scroll"))
        .auto_shrink([false, false]);
    if let Some(offset) = force_offset {
        area = area.vertical_scroll_offset(offset);
    }
    // 命中范围先换算成字节区间（一次性），layouter 里只按区间切片。
    // 必须在构造 TextEdit（它会 &mut text）之前算。
    let ranges = std::sync::Arc::new(byte_ranges(text, highlights));
    // 编辑区（那块白底）要始终铺满面板：按当前可用高度换算成行数。
    // 写死行数会在窗口放大后留下一条灰底，窗口缩小时又多出无谓的纵向滚动。
    let row_height = ui.text_style_height(&egui::TextStyle::Monospace).max(1.0);
    let viewport_height = ui.available_height().max(row_height);
    let visible_rows = ((viewport_height / row_height).ceil() as usize).max(3);
    let output = area.show(ui, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
        let mut edit = egui::TextEdit::multiline(text)
            .id(id.with("text"))
            .font(egui::TextStyle::Monospace)
            .code_editor()
            .desired_width(f32::INFINITY)
            .desired_rows(visible_rows)
            .lock_focus(true);
        let mut layouter_holder;
        {
            let ranges = std::sync::Arc::clone(&ranges);
            // egui 0.38 的 `layouter` 要求 `&mut dyn FnMut`，所以闭包得活过这个表达式
            let inner = std::rc::Rc::clone(&layout.inner);
            layouter_holder =
                move |ui: &egui::Ui, buffer: &dyn egui::TextBuffer, wrap_width: f32| {
                    let text = buffer.as_str();
                    let font = egui::TextStyle::Monospace.resolve(ui.style());
                    let effective_wrap = wrap_width;
                    // 命中判断单独作用域：`borrow()` 的守卫若跨到 `borrow_mut()` 会直接 panic
                    // （实测踩过：RefCell already borrowed，程序启动即崩）
                    let hit = {
                        let guard = inner.borrow();
                        match guard.cached.as_ref() {
                            Some(cached)
                                // freeze 时忽略宽度差异：拖动中沿用旧 galley，松手后再真重排
                                if cached.text_version == text_version
                                    && cached.highlight_version == highlight_version
                                    && (freeze || (cached.wrap - effective_wrap).abs() < 0.5) =>
                            {
                                Some(cached.galley.clone())
                            }
                            _ => None,
                        }
                    };
                    if let Some(galley) = hit {
                        inner.borrow_mut().hits += 1;
                        return galley;
                    }
                    let mut job = egui::text::LayoutJob::default();
                    job.wrap.max_width = effective_wrap;
                    let mut cursor = 0usize;
                    for &(start, end, current) in ranges.iter() {
                        let start = start.max(cursor).min(text.len());
                        let end = end.min(text.len());
                        if start > cursor {
                            job.append(&text[cursor..start], 0.0, plain_format(&font, ui));
                        }
                        if end > start {
                            let mut format = plain_format(&font, ui);
                            // 当前命中用琥珀色，其余命中用浅黄（参照 VNote 的 SearchConfig 观感）
                            format.background = if current {
                                egui::Color32::from_rgb(0xff, 0xc0, 0x2c)
                            } else {
                                egui::Color32::from_rgb(0xff, 0xe2, 0x8c)
                            };
                            job.append(&text[start..end], 0.0, format);
                        }
                        cursor = end.max(cursor);
                    }
                    if cursor < text.len() {
                        job.append(&text[cursor..], 0.0, plain_format(&font, ui));
                    }
                    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
                    {
                        let mut guard = inner.borrow_mut();
                        guard.cached = Some(CachedGalley {
                            text_version,
                            highlight_version,
                            wrap: effective_wrap,
                            galley: galley.clone(),
                        });
                        guard.misses += 1;
                    }
                    galley
                };
            edit = edit.layouter(&mut layouter_holder);
        }
        let out = edit.show(ui);
        let mut computed_jump = None;
        let mut computed_line_jump = None;
        if let Some(line) = jump_to_line {
            // 行号 → 字符偏移 → galley 里的 y；与查找跳转共用同一套"下一帧精确落位"
            if let Some(char_index) = char_offset_of_line(&out.galley.text(), line) {
                let caret = out
                    .galley
                    .pos_from_cursor(egui::text::CCursor::new(char_index));
                computed_line_jump = Some(caret.top().max(0.0));
            }
        }
        if let Some(char_index) = jump_to_char {
            let end_char: usize = out.galley.end().index.into();
            let char_index = char_index.min(end_char);
            // 用 galley 里的光标矩形算"该行在内容坐标系里的 y"，再折算成滚动偏移。
            // 不走 ui.scroll_to_rect：那条路会与 TextEdit 自己的"保持光标可见"逻辑
            // 互相覆盖，结果是跳过去又被拉回来。这里只算出目标值，由外层精确落位。
            let caret = out
                .galley
                .pos_from_cursor(egui::text::CCursor::new(char_index));
            let viewport_h = ui.clip_rect().height().max(1.0);
            let wanted = caret.top() - viewport_h * 0.35;
            computed_jump = Some(wanted.max(0.0));
        }
        (
            out.response.changed(),
            computed_jump,
            computed_line_jump,
            out.galley.clone(),
        )
    });
    let offset = output.state.clamped_offset().y;
    let max_offset = (output.content_size.y - output.inner_rect.height()).max(0.0);
    let jump_offset = output
        .inner
        .1
        .map(|wanted| wanted.min(max_offset));
    let line_jump_offset = output
        .inner
        .2
        .map(|wanted| wanted.min(max_offset));
    // 顶部行号：用 ScrollArea 的内容偏移量在 galley 的行表里二分（内容坐标，不受屏幕位置影响）
    let galley = &output.inner.3;
    let top_line = top_visible_line(galley, offset);
    EditorOutput {
        offset,
        max_offset,
        changed: output.inner.0,
        jump_offset,
        top_line,
        line_jump_offset,
    }
}

/// 把光标/选区放到指定字符范围（查找、替换跳转用）。
pub fn set_selection(ctx: &egui::Context, id: egui::Id, start_char: usize, end_char: usize) {
    let text_id = id.with("text");
    let range = egui::text_selection::CCursorRange::two(
        egui::text::CCursor::new(start_char),
        egui::text::CCursor::new(end_char),
    );
    if let Some(mut state) = egui::widgets::text_edit::TextEditState::load(ctx, text_id) {
        state.cursor.set_char_range(Some(range));
        state.store(ctx, text_id);
    }
    ctx.memory_mut(|memory| memory.request_focus(text_id));
}

/// 只把选区放过去，不抢焦点（双击结果列表时用：跳转后用户还要继续点列表）。
pub fn set_selection_unfocused(
    ctx: &egui::Context,
    id: egui::Id,
    start_char: usize,
    end_char: usize,
) {
    let text_id = id.with("text");
    let range = egui::text_selection::CCursorRange::two(
        egui::text::CCursor::new(start_char),
        egui::text::CCursor::new(end_char),
    );
    if let Some(mut state) = egui::widgets::text_edit::TextEditState::load(ctx, text_id) {
        state.cursor.set_char_range(Some(range));
        state.store(ctx, text_id);
    }
}

/// 行号（1-based）→ 该行首字符的字符下标。
fn char_offset_of_line(text: &str, line: usize) -> Option<usize> {
    if line <= 1 {
        return Some(0);
    }
    let mut current = 1usize;
    let mut char_index = 0usize;
    for ch in text.chars() {
        char_index += 1;
        if ch == '\n' {
            current += 1;
            if current == line {
                return Some(char_index);
            }
        }
    }
    // 行号超出：夹到最后
    (line > current).then_some(text.chars().count())
}

/// 视口顶部那一行的行号（1-based）。
///
/// 直接读 galley 里每一行（`PlacedRow`）的位置做二分：`galley_pos_y` 是文本内容在屏幕上的
/// 起点，`clip_top` 是视口上边界，两者相减就是内容被卷上去多少。找到该位置所在的行，
/// 再数一下它之前有多少个换行，就是行号。不假设行高一致（公式/大字号行会更高）。
fn top_visible_line(galley: &egui::Galley, scrolled: f32) -> usize {
    let scrolled = scrolled.max(0.0);
    if galley.rows.is_empty() {
        return 1;
    }
    // 二分：第一个"底部越过 scrolled"的显示行
    let mut low = 0usize;
    let mut high = galley.rows.len();
    while low < high {
        let mid = (low + high) / 2;
        let row = &galley.rows[mid];
        if row.pos.y + row.height() <= scrolled {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    let row_index = low.min(galley.rows.len() - 1);
    // 显示行 ≠ 源码行：一段长文字折行后会占多个显示行。
    // 数一下这一行之前有多少个"以换行结尾"的显示行，就是源码行号。
    let mut line = 1usize;
    for row in galley.rows.iter().take(row_index) {
        if row.ends_with_newline {
            line += 1;
        }
    }
    line
}

#[cfg(test)]
mod line_tests {
    use super::*;

    fn galley(lines: usize) -> std::sync::Arc<egui::Galley> {
        let ctx = egui::Context::default();
        let mut job = egui::text::LayoutJob::default();
        for index in 0..lines {
            job.append(
                &format!("line {index}\n"),
                0.0,
                egui::TextFormat::simple(
                    egui::FontId::monospace(14.0),
                    egui::Color32::BLACK,
                ),
            );
        }
        ctx.fonts_mut(|fonts| fonts.layout_job(job))
    }

    #[test]
    fn top_line_follows_scroll_offset() {
        let galley = galley(200);
        let row_height = galley.rows[0].height();
        assert!(row_height > 1.0, "行高异常: {row_height}");
        // 不折行时，显示行与逻辑行一一对应
        assert_eq!(top_visible_line(&galley, 0.0), 1);
        assert_eq!(top_visible_line(&galley, row_height * 20.0 + 1.0), 21);
        assert_eq!(top_visible_line(&galley, row_height * 50.0 + 1.0), 51);
    }

    #[test]
    fn top_line_counts_logical_lines_not_wrapped_rows() {
        // 一行很长的文字会折成多个显示行，但行号必须按源码行算
        let ctx = egui::Context::default();
        let mut job = egui::text::LayoutJob::default();
        for index in 0..6 {
            let body = if index == 2 {
                "很长的行".repeat(30)
            } else {
                format!("第 {index} 行")
            };
            job.append(
                &format!("{body}\n"),
                0.0,
                egui::TextFormat::simple(egui::FontId::monospace(14.0), egui::Color32::BLACK),
            );
        }
        job.wrap.max_width = 120.0; // 强制折行
        let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
        assert!(
            galley.rows.len() > 8,
            "应出现折行：显示行 {} 条",
            galley.rows.len()
        );
        // 滚到显示行末尾，逻辑行号不能超过 6
        let last_y = galley.rows.last().map(|row| row.pos.y).unwrap_or(0.0);
        // 6 个以换行结尾的逻辑行 = 第 1..6 行 + 末尾空行（第 7 行），滚到底不能超过 7
        assert_eq!(top_visible_line(&galley, last_y + 1.0), 7);
        // 关键：中途某个显示行处的行号必须远小于显示行数（说明按逻辑行算，不是按显示行）
        let mid_y = galley.rows[8].pos.y;
        let mid_line = top_visible_line(&galley, mid_y);
        assert!(
            mid_line < 8,
            "显示行 8 处的逻辑行号应小于 8，实际 {mid_line}"
        );
    }

    #[test]
    fn char_offset_of_line_walks_newlines() {
        let text = "a\nbb\nccc\ndddd";
        assert_eq!(char_offset_of_line(text, 1), Some(0));
        assert_eq!(char_offset_of_line(text, 2), Some(2));
        assert_eq!(char_offset_of_line(text, 3), Some(5));
        assert_eq!(char_offset_of_line(text, 4), Some(9));
    }
}

#[cfg(test)]
mod highlight_tests {
    use super::*;

    #[test]
    fn byte_ranges_maps_chars_to_bytes() {
        let text = "abc关键词def";
        let got = byte_ranges(
            text,
            &[Highlight {
                start: 3,
                end: 6,
                current: true,
            }],
        );
        assert_eq!(got.len(), 1, "应有一处高亮: {got:?}");
        assert_eq!(&text[got[0].0..got[0].1], "关键词");
        assert!(got[0].2, "应标记为当前命中");
    }

    #[test]
    fn byte_ranges_handles_several_and_tail() {
        let text = "ab_cd_ef";
        let got = byte_ranges(
            text,
            &[
                Highlight { start: 0, end: 2, current: false },
                Highlight { start: 3, end: 5, current: false },
                Highlight { start: 6, end: 8, current: true },
            ],
        );
        let parts: Vec<&str> = got.iter().map(|(s, e, _)| &text[*s..*e]).collect();
        assert_eq!(parts, vec!["ab", "cd", "ef"]);
        assert!(got[2].2, "最后一处是当前命中");
    }

    #[test]
    fn byte_ranges_empty_input() {
        assert!(byte_ranges("abc", &[]).is_empty());
        assert!(byte_ranges("", &[Highlight { start: 0, end: 0, current: false }]).is_empty());
    }
}
