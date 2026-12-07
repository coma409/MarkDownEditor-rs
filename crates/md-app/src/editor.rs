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

/// 画编辑区并返回滚动/修改信息。
///
/// `jump_to_char` 是"跳到某个字符位置"的请求（查找结果跳转用）：用 `TextEdit` 已经排好的
/// galley 查出该字符的光标矩形，算出目标滚动偏移交给调用方在下一帧精确落位。
/// 不重排文本、也不走 `ui.scroll_to_rect`（那条路会与 TextEdit 自己的"保持光标可见"互相覆盖，
/// 表现为"跳过去又被拉回来"）。
pub fn show(
    ui: &mut egui::Ui,
    text: &mut String,
    id: egui::Id,
    force_offset: Option<f32>,
    jump_to_char: Option<usize>,
    jump_to_line: Option<usize>,
) -> EditorOutput {
    let mut area = egui::ScrollArea::vertical()
        .id_salt(id.with("scroll"))
        .auto_shrink([false, false]);
    if let Some(offset) = force_offset {
        area = area.vertical_scroll_offset(offset);
    }
    let output = area.show(ui, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
        let out = egui::TextEdit::multiline(text)
            .id(id.with("text"))
            .font(egui::TextStyle::Monospace)
            .code_editor()
            .desired_width(f32::INFINITY)
            .desired_rows(48)
            .lock_focus(true)
            .show(ui);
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
