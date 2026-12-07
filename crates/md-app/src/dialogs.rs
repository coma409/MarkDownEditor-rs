//! 查找 / 替换浮动窗口（对应旧版 Electron 的 auxiliary window）。
//!
//! 结果列表是可点的：**双击某条结果**就把编辑区滚到那处并选中匹配文本
//! （单击也会跳转，双击额外把焦点交给编辑区，方便立刻接着改）。
//! 列表本身用 `show_rows` 虚拟化，几十万条命中也不会卡。

use eframe::egui;
use md_core::search::{self, Match};

/// 一条命中的展示信息（按内容缓存，避免每帧重算）。
struct RowInfo {
    /// 1-based 行号
    line: usize,
    /// 该行内容（去掉首尾空白，过长则截断）
    snippet: String,
    /// 在 snippet 内的高亮区间（字符下标）
    highlight: Option<(usize, usize)>,
}

/// 查找/替换窗口的状态。
#[derive(Default)]
pub struct FindState {
    pub query: String,
    pub replacement: String,
    pub use_regex: bool,
    /// 区分大小写（VNote 的 CaseSensitive）
    pub case_sensitive: bool,
    /// 全字匹配（VNote 的 WholeWordOnly）
    pub whole_word: bool,
    pub matches: Vec<Match>,
    pub index: usize,
    pub error: Option<String>,
    /// 查询条件变化后需要重算匹配
    pub stale: bool,
    /// 当前文本的"行首字节偏移"表，用来把匹配位置换算成行号
    line_starts: Vec<usize>,
    /// 与 `matches` 一一对应的展示信息
    rows: Vec<RowInfo>,
    /// 需要把结果列表滚到这一条（上一个/下一个之后自动跟随）
    scroll_to: Option<usize>,
}

/// 单条结果的最大展示宽度（字符数）
const SNIPPET_CHARS: usize = 96;

impl FindState {
    /// 重新计算匹配（文本或选项变化后调用）。
    /// 当前的查找选项。
    pub fn options(&self) -> search::SearchOptions {
        search::SearchOptions::default()
            .with_regex(self.use_regex)
            .with_case_sensitive(self.case_sensitive)
            .with_whole_word(self.whole_word)
    }

    pub fn refresh(&mut self, text: &str) {
        self.stale = false;
        self.line_starts = line_starts(text);
        if self.query.is_empty() {
            self.matches.clear();
            self.rows.clear();
            self.index = 0;
            self.error = None;
            return;
        }
        match search::find_all_with(text, &self.query, self.options()) {
            Ok(matches) => {
                self.error = None;
                self.rows = matches
                    .iter()
                    .map(|m| row_info(text, &self.line_starts, m))
                    .collect();
                self.matches = matches;
                if self.index >= self.matches.len() {
                    self.index = 0;
                }
            }
            Err(err) => {
                self.error = Some(err);
                self.matches.clear();
                self.rows.clear();
                self.index = 0;
            }
        }
    }

    /// 跳到第 `index` 条命中（并让结果列表跟随滚动）。
    pub fn select(&mut self, index: usize) {
        if self.matches.is_empty() {
            return;
        }
        self.index = index.min(self.matches.len() - 1);
        self.scroll_to = Some(self.index);
    }

    /// 当前命中所处的行号（1-based，展示/自检用）。
    pub fn current_row(&self) -> Option<usize> {
        self.rows.get(self.index).map(|row| row.line)
    }

    /// 当前命中所在的源码行号（1-based）——预览侧据此按行同步（VNote 的
    /// `navigateToSourcePosition` 也是把行号发给渲染侧的）。
    pub fn current_line(&self) -> Option<usize> {
        self.rows.get(self.index).map(|row| row.line)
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

/// 算出所有行首的字节偏移。
fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = Vec::with_capacity(text.len() / 40 + 1);
    starts.push(0);
    for (offset, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(offset + 1);
        }
    }
    starts
}

/// 某字节偏移所在的行号（0-based）。
fn line_of(starts: &[usize], byte: usize) -> usize {
    match starts.binary_search(&byte) {
        Ok(index) => index,
        Err(index) => index.saturating_sub(1),
    }
}

fn row_info(text: &str, starts: &[usize], m: &Match) -> RowInfo {
    let line_index = line_of(starts, m.start);
    let line_start = starts.get(line_index).copied().unwrap_or(0);
    let line_end = starts
        .get(line_index + 1)
        .map(|next| next.saturating_sub(1))
        .unwrap_or(text.len())
        .min(text.len());
    let line_text = text.get(line_start..line_end).unwrap_or("");

    // 截断过长的行，保证命中片段仍在窗口内
    let match_in_line = m.start.saturating_sub(line_start);
    let chars: Vec<char> = line_text.chars().collect();
    let match_start_char = line_text
        .get(..match_in_line.min(line_text.len()))
        .map(|prefix| prefix.chars().count())
        .unwrap_or(0);
    let lead = line_text.len() - line_text.trim_start().len();
    let lead_chars = line_text
        .get(..lead.min(line_text.len()))
        .map(|prefix| prefix.chars().count())
        .unwrap_or(0);

    let (from, to) = if chars.len() <= SNIPPET_CHARS {
        (0, chars.len())
    } else {
        // 让命中落在窗口中部
        let half = SNIPPET_CHARS / 2;
        let from = match_start_char.saturating_sub(half);
        let from = from.min(chars.len() - SNIPPET_CHARS);
        (from, from + SNIPPET_CHARS)
    };
    let mut snippet: String = chars[from..to].iter().collect();
    let trimmed_start = snippet.len() - snippet.trim_start().len();
    let trimmed_end = snippet.trim_end().len();
    let prefix_ellipsis = from > 0;
    let suffix_ellipsis = to < chars.len();
    if trimmed_end > trimmed_start {
        snippet = snippet[trimmed_start..trimmed_end].to_string();
    }

    // 命中在截断后 snippet 里的字符位置
    let highlight = if match_start_char >= from && match_start_char <= to {
        let start = match_start_char
            .saturating_sub(from)
            .saturating_sub(trimmed_start);
        let end = start
            + text
                .get(m.start..m.end)
                .map(|hit| hit.chars().count())
                .unwrap_or(0)
                .min(snippet.chars().count().saturating_sub(start));
        Some((start, end))
    } else {
        None
    };

    let mut display = String::new();
    if prefix_ellipsis {
        display.push('…');
    }
    display.push_str(&snippet);
    if suffix_ellipsis {
        display.push('…');
    }
    let _ = lead_chars;
    RowInfo {
        line: line_index + 1,
        snippet: display,
        highlight: highlight.map(|(start, end)| {
            let shift = if prefix_ellipsis { 1 } else { 0 };
            (start + shift, end + shift)
        }),
    }
}

/// 窗口交互结果。
#[derive(Default)]
pub struct FindUiOutput {
    pub next: bool,
    pub prev: bool,
    pub replace_all: bool,
    /// 替换一处后继续找下一处（VNote 的 replaceAndFind）
    pub replace_and_find: bool,
    pub replace_one: bool,
    pub close: bool,
    /// 要跳到的命中下标
    pub go_to: Option<usize>,
    /// 该跳转是否来自双击（双击额外把焦点交给编辑区）
    pub jump_focus_editor: bool,
}

/// 画查找/替换窗口。
/// 停靠式查找/替换面板（参照 VNote：查找栏嵌在窗口里，不是浮窗）。
///
/// 早先用 `egui::Window` 做浮窗，但它会被应用自己的面板内容盖住（本应用的界面是从
/// `App::ui` 的根 Ui 里用 Panel 铺出来的，浮窗的图层顺序不可靠）。改成右侧停靠面板后，
/// 由布局分配空间，既不遮挡预览，也不会出现"文字透上来"的观感。
pub fn show(
    ui: &mut egui::Ui,
    state: &mut FindState,
    show_find: &mut bool,
    show_replace: &mut bool,
    seed: Option<&str>,
) -> FindUiOutput {
    // 打开面板时用编辑区里选中的文字预填（VNote 的 FindAndReplaceWidget2::open(text)）
    if let Some(seed) = seed {
        if state.query != seed {
            state.query = seed.to_string();
            state.stale = true;
        }
    }
    let mut output = FindUiOutput::default();
    if !*show_find && !*show_replace {
        return output;
    }
    let title = if *show_replace { "替换" } else { "查找" };
    egui::Panel::right("find-panel")
        .resizable(true)
        .default_size(400.0)
        .min_size(320.0)
        .max_size(640.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(title).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("关闭").on_hover_text("Esc").clicked() {
                        output.close = true;
                    }
                });
            });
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
            });
            ui.horizontal(|ui| {
                ui.add_space(38.0);
                if ui.checkbox(&mut state.use_regex, "正则").changed() {
                    state.stale = true;
                }
                if ui.checkbox(&mut state.case_sensitive, "区分大小写").changed() {
                    state.stale = true;
                }
                if ui.checkbox(&mut state.whole_word, "全字匹配").changed() {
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
                    if ui
                        .button("替换并查找")
                        .on_hover_text("替换当前命中，并自动跳到下一处")
                        .clicked()
                    {
                        output.replace_one = true;
                        output.replace_and_find = true;
                    }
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
            } else if !state.query.is_empty() && state.matches.is_empty() {
                ui.label(
                    egui::RichText::new("没有找到匹配项")
                        .color(egui::Color32::from_rgb(0xc0, 0x39, 0x2b))
                        .small(),
                );
            }
            if !state.rows.is_empty() {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("双击结果跳到该处")
                            .small()
                            .color(egui::Color32::from_gray(0x80)),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(format!("共 {} 处", state.rows.len()))
                                .small()
                                .color(egui::Color32::from_gray(0x80)),
                        );
                    });
                });
                // 虚拟化列表：几十万条命中也不会卡
                let row_height = ui.text_style_height(&egui::TextStyle::Small) + 6.0;
                let total = state.rows.len();
                let mut area = egui::ScrollArea::vertical()
                    .max_height(220.0)
                    .id_salt("find-matches");
                if let Some(index) = state.scroll_to.take() {
                    // 让当前条留在视口中部
                    let offset = (index as f32 * row_height - 90.0).max(0.0);
                    area = area.vertical_scroll_offset(offset);
                }
                area.show_rows(ui, row_height, total, |ui, range| {
                    for index in range {
                        let row = &state.rows[index];
                        let selected = index == state.index;
                        let response = ui
                            .horizontal(|ui| {
                                let label = egui::RichText::new(format!("{}", row.line))
                                    .monospace()
                                    .small()
                                    .color(egui::Color32::from_gray(0x90));
                                ui.add_sized([44.0, row_height], egui::Label::new(label));
                                snippet_ui(ui, row, selected);
                            })
                            .response
                            .interact(egui::Sense::click());
                        if selected {
                            ui.painter().rect_stroke(
                                response.rect,
                                2.0,
                                ui.visuals().selection.stroke,
                                egui::StrokeKind::Inside,
                            );
                        }
                        if let Some((hit, focus)) = row_activation(
                            total,
                            index,
                            response.double_clicked() || response.clicked(),
                            response.double_clicked(),
                        ) {
                            output.go_to = Some(hit);
                            output.jump_focus_editor = focus;
                        }
                    }
                });
            }
        });
    if output.close {
        *show_find = false;
        *show_replace = false;
        output.close = false;
    }
    output
}

/// 结果行被点击后的动作：`(要跳到的命中下标, 是否把焦点交给编辑区)`。
///
/// 单击与双击都跳转；双击额外抢焦点（用户点完可以直接接着改），单击则保留焦点在结果列表里，
/// 方便连续点几条看。
pub fn row_activation(
    count: usize,
    index: usize,
    clicked: bool,
    double_clicked: bool,
) -> Option<(usize, bool)> {
    if !clicked || index >= count {
        return None;
    }
    Some((index, double_clicked))
}

/// 画一行的上下文片段：命中的那一段单独着色加底色，方便一眼扫到。
fn snippet_ui(ui: &mut egui::Ui, row: &RowInfo, selected: bool) {
    let size = (ui.text_style_height(&egui::TextStyle::Small) * 0.92).max(10.0);
    let base = if selected {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().text_color()
    };
    let Some((start, end)) = row.highlight else {
        ui.add(
            egui::Label::new(
                egui::RichText::new(row.snippet.clone())
                    .monospace()
                    .size(size)
                    .color(base),
            )
            .truncate()
            .selectable(false),
        );
        return;
    };
    let chars: Vec<char> = row.snippet.chars().collect();
    let start = start.min(chars.len());
    let end = end.clamp(start, chars.len());
    let before: String = chars[..start].iter().collect();
    let hit: String = chars[start..end].iter().collect();
    let after: String = chars[end..].iter().collect();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        if !before.is_empty() {
            ui.add(
                egui::Label::new(egui::RichText::new(before).monospace().size(size).color(base))
                    .selectable(false),
            );
        }
        ui.add(
            egui::Label::new(
                egui::RichText::new(hit)
                    .monospace()
                    .size(size)
                    .color(ui.visuals().strong_text_color())
                    .background_color(egui::Color32::from_rgb(0xff, 0xe0, 0x82)),
            )
            .selectable(false),
        );
        if !after.is_empty() {
            ui.add(
                egui::Label::new(egui::RichText::new(after).monospace().size(size).color(base))
                    .selectable(false),
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with(text: &str, query: &str) -> FindState {
        let mut state = FindState::default();
        state.query = query.to_string();
        state.stale = true;
        state.refresh(text);
        state
    }

    #[test]
    fn counts_matches_and_maps_line_numbers() {
        let text = "第一行 甲\n第二行 乙 乙\n第三行 甲\n";
        let state = state_with(text, "甲");
        assert_eq!(state.matches.len(), 2);
        assert_eq!(state.rows[0].line, 1);
        assert_eq!(state.rows[1].line, 3);
        assert!(state.rows[0].snippet.contains("甲"));
    }

    #[test]
    fn keeps_hit_inside_snippet_for_very_long_lines() {
        // 300 个字符的长行，命中在第 250 个字符处：截断窗口必须包含命中
        let mut line = String::new();
        for index in 0..300 {
            line.push(if index == 250 { '★' } else { 'x' });
        }
        let text = format!("{line}\n");
        let state = state_with(&text, "★");
        assert_eq!(state.matches.len(), 1);
        let row = &state.rows[0];
        assert!(row.snippet.contains('★'), "命中被截掉了：{}", row.snippet);
        assert!(row.snippet.chars().count() <= SNIPPET_CHARS + 2);
        let (start, end) = row.highlight.expect("长行命中应当有高亮区间");
        let chars: Vec<char> = row.snippet.chars().collect();
        assert!(start < end && end <= chars.len());
        assert_eq!(chars[start..end].iter().collect::<String>(), "★");
    }

    #[test]
    fn highlight_is_char_safe_with_cjk_and_emoji() {
        let text = "前缀 中文😀 目标词 后缀\n";
        let state = state_with(text, "目标词");
        let row = &state.rows[0];
        let (start, end) = row.highlight.expect("应当有高亮");
        let chars: Vec<char> = row.snippet.chars().collect();
        assert_eq!(chars[start..end].iter().collect::<String>(), "目标词");
    }

    #[test]
    fn single_click_jumps_without_focus_double_click_focuses() {
        assert_eq!(row_activation(10, 3, true, false), Some((3, false)));
        assert_eq!(row_activation(10, 3, true, true), Some((3, true)));
        // 未点击、越界都不该触发
        assert_eq!(row_activation(10, 3, false, false), None);
        assert_eq!(row_activation(10, 10, true, false), None);
    }

    #[test]
    fn select_clamps_and_requests_list_follow() {
        let state_text = "甲\n乙\n甲\n";
        let mut state = state_with(state_text, "甲");
        state.select(99);
        assert_eq!(state.index, 1, "越界应夹到最后一个");
        assert_eq!(state.scroll_to, Some(1), "要让结果列表跟到当前条");
        state.select(0);
        assert_eq!(state.index, 0);
        assert_eq!(state.scroll_to, Some(0));
    }

    #[test]
    fn empty_query_clears_results() {
        let mut state = state_with("abc", "");
        assert!(state.matches.is_empty());
        assert!(state.rows.is_empty());
        assert!(state.current_char_range("abc").is_none());
    }
}
