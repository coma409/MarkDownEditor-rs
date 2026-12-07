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
        (out.response.changed(), computed_jump)
    });
    let offset = output.state.clamped_offset().y;
    let max_offset = (output.content_size.y - output.inner_rect.height()).max(0.0);
    let jump_offset = output
        .inner
        .1
        .map(|wanted| wanted.min(max_offset));
    EditorOutput {
        offset,
        max_offset,
        changed: output.inner.0,
        jump_offset,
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
