//! 编辑区：多行纯文本编辑器（对应旧版左半边 `<textarea>`）。

use eframe::egui;

pub struct EditorOutput {
    /// 当前滚动位置
    pub offset: f32,
    /// 最大可滚动距离
    pub max_offset: f32,
    /// 本帧内容是否被修改
    pub changed: bool,
}

/// 画编辑区并返回滚动/修改信息。
pub fn show(
    ui: &mut egui::Ui,
    text: &mut String,
    id: egui::Id,
    force_offset: Option<f32>,
) -> EditorOutput {
    let mut area = egui::ScrollArea::vertical()
        .id_salt(id.with("scroll"))
        .auto_shrink([false, false]);
    if let Some(offset) = force_offset {
        area = area.vertical_scroll_offset(offset);
    }
    let output = area.show(ui, |ui| {
        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
        let response = ui.add(
            egui::TextEdit::multiline(text)
                .id(id.with("text"))
                .font(egui::TextStyle::Monospace)
                .code_editor()
                .desired_width(f32::INFINITY)
                .desired_rows(48)
                .lock_focus(true),
        );
        response.changed()
    });
    let offset = output.state.clamped_offset().y;
    let max_offset = (output.content_size.y - output.inner_rect.height()).max(0.0);
    EditorOutput {
        offset,
        max_offset,
        changed: output.inner,
    }
}

/// 把光标/选区放到指定字符范围（查找、替换跳转用）。
pub fn set_selection(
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
    ctx.memory_mut(|memory| memory.request_focus(text_id));
}
