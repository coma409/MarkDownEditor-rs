//! 查找 / 替换浮动窗口（对应旧版 Electron 的 auxiliary window）。

use eframe::egui;
use md_core::search::{self, Match};

/// 查找/替换窗口的状态。
#[derive(Default)]
pub struct FindState {
    pub query: String,
    pub replacement: String,
    pub use_regex: bool,
    pub replace_all: bool,
    pub matches: Vec<Match>,
    pub index: usize,
    pub error: Option<String>,
    /// 查询条件变化后需要重算匹配
    pub stale: bool,
}

impl FindState {
    /// 重新计算匹配（文本或选项变化后调用）。
    pub fn refresh(&mut self, text: &str) {
        self.stale = false;
        if self.query.is_empty() {
            self.matches.clear();
            self.index = 0;
            self.error = None;
            return;
        }
        match search::find_all(text, &self.query, self.use_regex) {
            Ok(matches) => {
                self.error = None;
                self.matches = matches;
                if self.index >= self.matches.len() {
                    self.index = 0;
                }
            }
            Err(err) => {
                self.error = Some(err);
                self.matches.clear();
                self.index = 0;
            }
        }
    }

    /// 当前匹配的字符范围（1-based 序号展示时用 `index + 1`）。
    pub fn current_char_range(&self, text: &str) -> Option<(usize, usize)> {
        let m = self.matches.get(self.index)?;
        Some((
            search::byte_to_char(text, m.start),
            search::byte_to_char(text, m.end),
        ))
    }
}

/// 窗口交互结果。
#[derive(Default)]
pub struct FindUiOutput {
    pub next: bool,
    pub prev: bool,
    pub replace_one: bool,
    pub replace_all: bool,
    pub close: bool,
    pub go_to: Option<usize>,
}

/// 画查找/替换窗口。
pub fn show(
    ctx: &egui::Context,
    state: &mut FindState,
    show_find: &mut bool,
    show_replace: &mut bool,
) -> FindUiOutput {
    let mut output = FindUiOutput::default();
    if !*show_find && !*show_replace {
        return output;
    }
    let title = if *show_replace { "替换" } else { "查找" };
    let mut open = true;
    egui::Window::new(title)
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-24.0, 96.0))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("查找：");
                let response = ui.add(
                    egui::TextEdit::singleline(&mut state.query)
                        .desired_width(240.0)
                        .hint_text("输入要查找的内容"),
                );
                if response.changed() {
                    state.stale = true;
                }
                if ui.checkbox(&mut state.use_regex, "正则").changed() {
                    state.stale = true;
                }
            });
            if *show_replace {
                ui.horizontal(|ui| {
                    ui.label("替换为：");
                    ui.add(
                        egui::TextEdit::singleline(&mut state.replacement).desired_width(240.0),
                    );
                });
            }
            ui.horizontal(|ui| {
                if ui.button("上一个").clicked() {
                    output.prev = true;
                }
                if ui.button("下一个").clicked() {
                    output.next = true;
                }
                let total = state.matches.len();
                let label = if total == 0 {
                    "0/0".to_string()
                } else {
                    format!("{}/{}", state.index + 1, total)
                };
                ui.label(egui::RichText::new(label).monospace());
                if *show_replace {
                    if ui.button("替换").clicked() {
                        output.replace_one = true;
                    }
                    ui.checkbox(&mut state.replace_all, "全部");
                    if ui.button("全部替换").clicked() {
                        output.replace_all = true;
                    }
                }
            });
            if let Some(err) = &state.error {
                ui.label(
                    egui::RichText::new(err)
                        .color(egui::Color32::from_rgb(0xc0, 0x39, 0x2b))
                        .small(),
                );
            }
            if !state.matches.is_empty() {
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(160.0)
                    .id_salt("find-matches")
                    .show(ui, |ui| {
                        for (index, m) in state.matches.iter().enumerate().take(200) {
                            let selected = index == state.index;
                            let label = format!(
                                "#{} 字节 {}..{}",
                                index + 1,
                                m.start,
                                m.end
                            );
                            if ui.selectable_label(selected, label).clicked() {
                                output.go_to = Some(index);
                            }
                        }
                    });
            }
        });
    if !open {
        output.close = true;
    }
    if output.close {
        *show_find = false;
        *show_replace = false;
        output.close = false;
    }
    output
}
