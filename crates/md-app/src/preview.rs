//! 原生预览渲染器：把 [`md_core::Block`] 直接画成 egui 控件。
//!
//! 这是"零 WebView"的关键一环：没有 HTML、没有 CSS、没有浏览器排版，
//! 标题/段落/列表/引用/表格/代码/图片/公式/图表全部由 egui 的绘制指令完成。
//!
//! 行内排版本文件自己实现（文本片段 + 公式/图片原子按**基线**对齐并折行），
//! 目的是让"公式与文字同一行"时也像印刷品那样基线一致；表格则是手绘等宽网格。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui;
use md_core::highlight;
use md_core::theme::Theme;
use md_core::{Align, Block, DiagramKind, Inline, ListItem, code_lang};

use crate::assets::{AssetCache, DiagramOutcome, MathOutcome};

/// 渲染一行所需的上下文（借用，避免与 App 的可变借用打架）。
pub struct PreviewCtx<'a> {
    pub theme: &'a Theme,
    pub cache: &'a mut AssetCache,
    pub base_dir: Option<PathBuf>,
    /// 预览区内容宽度（点）。由调用方给定，避免 ScrollArea 内部宽度语义摇摆。
    pub width: f32,
    /// 正在"只测尺寸"：公式只算排版尺寸，不光栅化（省掉测量阶段的重复开销）
    pub measuring: bool,
}

impl PreviewCtx<'_> {
    fn color(&self, rgb: md_core::Rgb) -> egui::Color32 {
        egui::Color32::from_rgb(rgb.0, rgb.1, rgb.2)
    }

    fn body_size(&self) -> f32 {
        self.theme.body_px
    }

    fn content_width(&self, ui: &egui::Ui) -> f32 {
        ui.available_width().min(self.width).max(120.0)
    }
}

/// 预览的高度缓存：渐进式测量 + 只绘制可见块。
///
/// 旧做法每帧把所有块排一遍——1.4 MB 的笔记要 400+ ms/帧。现在：
/// * **绘制**只走视口附近的十来块；
/// * **测量**先给个估算值把滚动范围撑起来，再按帧限时（默认 8 ms）逐步测准，
///   视口内的块则优先当场测——滚动不会出现空白。
/// 测量导致视口上方高度变化时，返回锚定增量给调用方补偿滚动位置，避免画面跳动。
#[derive(Default)]
pub struct LayoutCache {
    revision: u64,
    width: f32,
    heights: Vec<f32>,
    measured: Vec<bool>,
    /// 每块的内容指纹：编辑后据此找出"没变的前缀/后缀"，只重排中间那段
    fingerprints: Vec<u64>,
    offsets: Vec<f32>,
    total: f32,
    dirty: bool,
}

impl LayoutCache {
    pub fn invalidate(&mut self) {
        self.revision = u64::MAX;
    }

    /// 编辑后的**增量**重建：公共前缀/后缀沿用旧高度，只有中间变动的块重新估算。
    ///
    /// 这一条很关键：整篇重置会让预览的滚动范围瞬间变样（全变估算值），
    /// 用户敲一个字就能看到右半边"整窗乱滚"。
    fn rebase(&mut self, blocks: &[Block], theme: &Theme, width: f32, revision: u64) {
        let new_fingerprints: Vec<u64> = blocks.iter().map(Block::fingerprint).collect();
        let old_len = self.fingerprints.len();
        if old_len != self.heights.len() || old_len == 0 || (self.width - width).abs() > 0.5 {
            self.reset(blocks, theme, width, revision);
            return;
        }
        // 公共前缀
        let mut prefix = 0;
        while prefix < new_fingerprints.len()
            && prefix < old_len
            && new_fingerprints[prefix] == self.fingerprints[prefix]
        {
            prefix += 1;
        }
        // 公共后缀（不与前缀重叠）
        let mut suffix = 0;
        while suffix + prefix < new_fingerprints.len()
            && suffix + prefix < old_len
            && new_fingerprints[new_fingerprints.len() - 1 - suffix]
                == self.fingerprints[old_len - 1 - suffix]
        {
            suffix += 1;
        }

        let mut heights = Vec::with_capacity(new_fingerprints.len());
        let mut measured = Vec::with_capacity(new_fingerprints.len());
        heights.extend_from_slice(&self.heights[..prefix]);
        measured.extend_from_slice(&self.measured[..prefix]);
        for block in &blocks[prefix..blocks.len() - suffix] {
            heights.push(estimate_height(block, theme, width));
            measured.push(false);
        }
        for index in 0..suffix {
            let old_index = old_len - suffix + index;
            heights.push(self.heights[old_index]);
            measured.push(self.measured[old_index]);
        }

        self.heights = heights;
        self.measured = measured;
        self.fingerprints = new_fingerprints;
        self.offsets = vec![0.0; self.heights.len() + 1];
        self.total = 0.0;
        self.revision = revision;
        self.width = width;
        self.dirty = true;
    }

    fn reset(&mut self, blocks: &[Block], theme: &Theme, width: f32, revision: u64) {
        self.heights = blocks
            .iter()
            .map(|block| estimate_height(block, theme, width))
            .collect();
        self.measured = vec![false; blocks.len()];
        self.fingerprints = blocks.iter().map(Block::fingerprint).collect();
        self.offsets = vec![0.0; blocks.len() + 1];
        self.total = 0.0;
        self.revision = revision;
        self.width = width;
        self.dirty = true;
    }

    fn reindex(&mut self) {
        let mut sum = 0.0;
        self.offsets[0] = 0.0;
        for (index, height) in self.heights.iter().enumerate() {
            sum += *height;
            self.offsets[index + 1] = sum;
        }
        self.total = sum;
        self.dirty = false;
    }

    /// 按**源码行号**查预览里的 y 偏移（参考 VNote `NodeLineMapper.getViewYOfLine`）。
    ///
    /// 二分找"起始行 <= 目标行"的最后一个块，取其内容 y。这样图片/代码块/表格高度不均时
    /// 也不会像按比例联动那样累积错位。
    pub fn y_of_line(&mut self, lines: &[usize], line: usize) -> Option<f32> {
        // 高度刚被测量更新过就必须先重算偏移表，否则会拿"估算时代"的旧 y 去落位
        if self.dirty {
            self.reindex();
        }
        if lines.is_empty() || self.offsets.len() < 2 {
            return None;
        }
        let count = lines.len().min(self.heights.len());
        if count == 0 {
            return None;
        }
        if line <= lines[0] {
            return Some(0.0);
        }
        // 最后一个 lines[index] <= line
        let mut low = 0usize;
        let mut high = count;
        while low < high {
            let mid = (low + high) / 2;
            if lines[mid] <= line {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        let index = low.saturating_sub(1).min(count - 1);
        Some(self.offsets[index])
    }

    /// 二分查第一个 `offset >= target` 的块序号。
    fn block_at(&self, target: f32) -> usize {
        let mut low = 0usize;
        let mut high = self.heights.len();
        while low < high {
            let mid = (low + high) / 2;
            if self.offsets[mid + 1] <= target {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        low.min(self.heights.len().saturating_sub(1))
    }
}

/// 估算块高度（只为撑起滚动范围，测量后会替换成真值）。
fn estimate_height(block: &Block, theme: &Theme, width: f32) -> f32 {
    let line = theme.body_px * 1.55;
    let chars_per_line = (width / (theme.body_px * 0.62)).max(8.0);
    let text_lines = |count: usize| ((count as f32 / chars_per_line).ceil()).max(1.0);
    match block {
        Block::Heading { level, .. } => {
            theme.heading_px(*level) * 1.5 + if *level >= 3 { 10.0 } else { 18.0 }
        }
        Block::Paragraph { inlines } => {
            let chars = md_core::inlines_text(inlines).chars().count();
            text_lines(chars) * line + 6.0
        }
        Block::Code { code, .. } => {
            let lines = code.lines().count() as f32;
            lines * theme.code_px * 1.45 + 52.0
        }
        Block::Quote { blocks } => blocks
            .iter()
            .map(|inner| estimate_height(inner, theme, width - 28.0))
            .sum::<f32>()
            + 20.0,
        Block::List { items, .. } => items
            .iter()
            .map(|item| {
                item.blocks
                    .iter()
                    .map(|inner| estimate_height(inner, theme, width - 24.0))
                    .sum::<f32>()
                    .max(line)
            })
            .sum::<f32>()
            + 8.0,
        Block::Table { rows, header, .. } => {
            (rows.len() + usize::from(!header.is_empty())) as f32 * 32.0 + 16.0
        }
        Block::Math { .. } => theme.math_px * 3.2 + 8.0,
        Block::Image { .. } => 220.0,
        Block::Rule => 25.0,
        Block::RawHtml { html } => text_lines(html.chars().count() / 2) * line,
    }
}

/// 每帧给"补测"留的时间预算（毫秒）。
const MEASURE_BUDGET_MS: f32 = 8.0;

/// 渲染整份文档（虚拟化 + 渐进测量），返回滚动锚定增量。
pub fn show(
    ui: &mut egui::Ui,
    blocks: &[Block],
    cx: &mut PreviewCtx<'_>,
    cache: &mut LayoutCache,
    revision: u64,
    live_resize: bool,
) -> PreviewFrame {
    ui.spacing_mut().item_spacing.y = 6.0;
    // 先铺底色。冻结期间内容宽度是旧值，窗口新暴露的那条区域没有任何块去画它，
    // 会露出窗口清屏色——eframe 默认是 rgba(12,12,12,180)，肉眼就是一块"黑影"。
    ui.painter().rect_filled(ui.clip_rect(), 0.0, ui.visuals().panel_fill);
    // 拖动/缩放窗口期间：沿用上一帧的宽度与高度，不重置、不测量。
    // 否则每次宽度变化都要重算 18 462 个块（实测 8.9-16.2 ms 一拍，串起来就是"拖动卡"）。
    // 首帧（或块数变了）没有可沿用的旧布局，此时必须正常建立一次，
    // 否则下面会拿空的 offsets 去索引（实测：启动即 panic，len is 0）
    // 拖动/缩放期**不冻结预览宽度**：预览每帧只画可见块、测量是渐进式的，
    // 按当前宽度走很便宜；反过来沿用旧宽度会让窗口变宽后右侧空出一大片
    // （用户看到的"拖拽黑影/空白带"就是这个——旧版那里露出的是近黑清屏色）。
    // 昂贵的是编辑区的整篇折行，那个由 app.rs 的 drag_freeze 负责冻结。
    let _ = live_resize;
    let width = cx.width;
    let width_changed = (cache.width - width).abs() > 0.5;
    if width_changed && cache.revision != u64::MAX {
        // 宽度变了，所有块的高度都得重算
        cache.reset(blocks, cx.theme, width, revision);
    } else if cache.revision != revision {
        // 内容变了：增量重建，别把整篇的测量结果都丢掉
        cache.rebase(blocks, cx.theme, width, revision);
    }
    if cache.dirty {
        cache.reindex();
    }
    if blocks.is_empty() {
        return PreviewFrame { anchor_delta: 0.0, first_block: 0 };
    }

    const FOOTER: f32 = 40.0;
    let (full_rect, _) = ui.allocate_exact_size(
        egui::vec2(width, (cache.total + FOOTER).max(1.0)),
        egui::Sense::hover(),
    );
    let clip = ui.clip_rect();
    let margin = (clip.height() * 0.5).max(240.0);
    let view_top = (clip.top() - full_rect.top() - margin).max(0.0);
    let view_bottom = (clip.bottom() - full_rect.top() + margin).max(0.0);
    let first = cache.block_at(view_top);
    let mut last = first;
    while last + 1 < blocks.len() && cache.offsets[last + 1] < view_bottom {
        last += 1;
    }

    // 1) 视口（含上下各半屏）内没测过的块：当场测准
    let anchor_before = cache.offsets[first];
    let mut measured_any = false;
    for index in first..=last.min(blocks.len() - 1) {
        if !cache.measured[index] {
            let height = measure_block(ui, &blocks[index], cx, width);
            cache.heights[index] = height;
            cache.measured[index] = true;
            measured_any = true;
        }
    }
    if measured_any {
        cache.dirty = true;
    }

    // 2) 剩下的按帧限时补齐（从第一块没测过的开始）
    let budget_start = std::time::Instant::now();
    let mut index = 0usize;
    let mut filled = false;
    while index < blocks.len() {
        if cache.measured[index] {
            index += 1;
            continue;
        }
        let height = measure_block(ui, &blocks[index], cx, width);
        cache.heights[index] = height;
        cache.measured[index] = true;
        filled = true;
        index += 1;
        if budget_start.elapsed().as_secs_f32() * 1000.0 > MEASURE_BUDGET_MS {
            break;
        }
    }
    if filled || measured_any {
        cache.dirty = true;
    }

    let mut anchor_delta = 0.0;
    if cache.dirty {
        cache.reindex();
        // 视口上方的块变高/变矮了：把滚动位置补偿回来，画面不跳
        let anchor_after = cache.offsets[first.min(cache.heights.len())];
        anchor_delta = anchor_after - anchor_before;
    }

    // 3) 只画可见块
    let mut y = cache.offsets[first];
    for index in first..=last.min(blocks.len() - 1) {
        let height = cache.heights[index];
        let top = full_rect.top() + y;
        let rect = egui::Rect::from_min_size(
            egui::pos2(full_rect.left(), top),
            egui::vec2(width, height),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.set_clip_rect(clip.intersect(ui.clip_rect()));
            block_ui(ui, &blocks[index], cx, 0);
        });
        y += height;
    }

    // 还没测完就再来一帧（渐进补齐）
    if cache.measured.iter().any(|done| !done) {
        ui.ctx().request_repaint();
    }
    PreviewFrame {
        anchor_delta,
        first_block: first,
    }
}

/// 一帧的预览输出（供调用方做滚动补偿与自检）。
pub struct PreviewFrame {
    /// 测量让视口上方变高/变矮时，需要补偿的滚动量
    pub anchor_delta: f32,
    /// 视口顶部的块序号——"编辑后画面有没有乱跳"就看它稳不稳
    pub first_block: usize,
}

/// 测一个块的真实高度（只排版不关心画到哪；离屏放置，绘制结果会被裁剪丢弃）。
fn measure_block(ui: &mut egui::Ui, block: &Block, cx: &mut PreviewCtx<'_>, width: f32) -> f32 {
    let probe = egui::Rect::from_min_size(egui::pos2(0.0, -1.0e6), egui::vec2(width, 10.0));
    let mut height = 0.0;
    cx.measuring = true;
    ui.scope_builder(egui::UiBuilder::new().max_rect(probe), |ui| {
        ui.set_width(width);
        block_ui(ui, block, cx, 0);
        height = ui.min_rect().height();
    });
    cx.measuring = false;
    let height = if height.is_finite() { height.max(1.0) } else { 1.0 };
    // 块之间原本靠 item_spacing 留 6px；现在是独立子 UI，间距记进块高度
    height + 6.0
}

fn block_ui(ui: &mut egui::Ui, block: &Block, cx: &mut PreviewCtx<'_>, indent: usize) {
    match block {
        Block::Heading { level, inlines } => {
            let size = cx.theme.heading_px(*level);
            ui.add_space(if *level >= 3 { 8.0 } else { 14.0 });
            let width = cx.content_width(ui);
            let color = egui::Color32::from_rgb(
                cx.theme.heading.0,
                cx.theme.heading.1,
                cx.theme.heading.2,
            );
            paragraph_with(ui, inlines, cx, color, true, Some(width));
            if *level <= 2 {
                let rect = ui.available_rect_before_wrap();
                ui.painter().hline(
                    rect.x_range(),
                    rect.top(),
                    egui::Stroke::new(1.0, cx.color(cx.theme.rule)),
                );
                let _ = size;
                ui.add_space(2.0);
            }
        }
        Block::Paragraph { inlines } => {
            let color = cx.color(cx.theme.text);
            paragraph_with(ui, inlines, cx, color, false, None);
        }
        Block::Code { lang, code } => {
            let lang_id = code_lang(lang);
            if let Some(kind) = lang_id.as_deref().and_then(DiagramKind::from_lang) {
                // 围栏参数（如 ```xychart horizontal）要并进源码首行
                let source = md_core::diagram::chart_source(lang_id.as_deref().unwrap_or_default(), code);
                diagram_ui(ui, kind, &source, cx);
            } else {
                code_block_ui(ui, code, lang_id.as_deref(), cx);
            }
        }
        Block::Quote { blocks } => {
            let reply = egui::Frame::new()
                .fill(cx.color(md_core::Rgb(0xf6, 0xf8, 0xfa)))
                .inner_margin(egui::Margin::symmetric(14, 8))
                .show(ui, |ui| {
                    for inner in blocks {
                        block_ui(ui, inner, cx, indent);
                    }
                });
            let rect = reply.response.rect;
            ui.painter().rect_filled(
                egui::Rect::from_min_size(rect.min, egui::vec2(4.0, rect.height())),
                0.0,
                cx.color(cx.theme.quote_bar),
            );
        }
        Block::List {
            ordered,
            start,
            tight,
            items,
        } => {
            ui.add_space(2.0);
            for (index, item) in items.iter().enumerate() {
                list_item_ui(ui, item, *ordered, *start, index, *tight, cx, indent);
            }
            ui.add_space(2.0);
        }
        Block::Table {
            aligns,
            header,
            rows,
        } => table_ui(ui, aligns, header, rows, cx),
        Block::Math { tex, display } => math_block_ui(ui, tex, *display, cx),
        Block::Image { url, title, alt } => image_block_ui(ui, url, title, alt, cx),
        Block::Rule => {
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);
        }
        // 原始 HTML 块：不自绘任意 HTML，但把标签剥掉留正文（纯标签块直接跳过）
        Block::RawHtml { html } => {
            let text = strip_html(html);
            if !text.trim().is_empty() {
                let color = cx.color(cx.theme.muted);
                let inlines = vec![Inline::Text(text)];
                paragraph_with(ui, &inlines, cx, color, false, None);
            }
        }
    }
}

fn list_item_ui(
    ui: &mut egui::Ui,
    item: &ListItem,
    ordered: bool,
    start: u64,
    index: usize,
    tight: bool,
    cx: &mut PreviewCtx<'_>,
    indent: usize,
) {
    let body_size = cx.body_size();
    let marker = match item.checked {
        Some(true) => "☑".to_string(),
        Some(false) => "☐".to_string(),
        None if ordered => format!("{}.", start + index as u64),
        None => "•".to_string(),
    };
    let marker_color = if item.checked == Some(true) {
        cx.color(cx.theme.link)
    } else {
        cx.color(cx.theme.muted)
    };
    ui.horizontal_top(|ui| {
        ui.add_space(indent as f32 * 18.0);
        ui.allocate_ui_with_layout(
            egui::vec2(22.0, body_size * 1.6),
            egui::Layout::right_to_left(egui::Align::TOP),
            |ui| {
                ui.label(
                    egui::RichText::new(marker)
                        .size(body_size)
                        .color(marker_color),
                );
            },
        );
        ui.vertical(|ui| {
            if tight {
                ui.spacing_mut().item_spacing.y = 2.0;
            }
            for block in &item.blocks {
                block_ui(ui, block, cx, indent + 1);
            }
        });
    });
}

// ---------------------------------------------------------------------------
// 表格：手绘等宽网格（列宽均分、同列对齐、同行等高）
// ---------------------------------------------------------------------------

fn table_ui(
    ui: &mut egui::Ui,
    aligns: &[Align],
    header: &[md_core::Cell],
    rows: &[Vec<md_core::Cell>],
    cx: &mut PreviewCtx<'_>,
) {
    let columns = header
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0))
        .max(1);
    let border = cx.color(cx.theme.table_border);
    let stroke = egui::Stroke::new(1.0, border);
    let padding = egui::vec2(8.0, 5.0);
    let total_width = cx.content_width(ui);
    // 列宽严格均分：同列的所有格子宽度一致，视觉上才是"一个表格"
    let column_width = ((total_width - (columns as f32 + 1.0)) / columns as f32).max(48.0);
    let inner_width = (column_width - padding.x * 2.0).max(24.0);
    let body_size = cx.body_size();
    let text_color = cx.color(cx.theme.text);
    let header_color = cx.color(cx.theme.heading);
    let header_bg = cx.color(cx.theme.table_header_bg);
    let mut row_index = 0usize;

    ui.add_space(4.0);
    // 表头
    if !header.is_empty() {
        let cells: Vec<&md_core::Cell> = (0..columns).map(|c| header.get(c).unwrap_or(&EMPTY_CELL)).collect();
        draw_table_row(
            ui,
            &cells,
            aligns,
            inner_width,
            padding,
            column_width,
            stroke,
            header_bg,
            header_color,
            body_size,
            true,
            cx,
            &mut row_index,
        );
    }
    // 数据行
    for row in rows {
        let cells: Vec<&md_core::Cell> = (0..columns).map(|c| row.get(c).unwrap_or(&EMPTY_CELL)).collect();
        draw_table_row(
            ui,
            &cells,
            aligns,
            inner_width,
            padding,
            column_width,
            stroke,
            egui::Color32::TRANSPARENT,
            text_color,
            body_size,
            false,
            cx,
            &mut row_index,
        );
    }
    ui.add_space(4.0);
}

static EMPTY_CELL: Vec<Inline> = Vec::new();

#[allow(clippy::too_many_arguments)]
fn draw_table_row(
    ui: &mut egui::Ui,
    cells: &[&md_core::Cell],
    aligns: &[Align],
    inner_width: f32,
    padding: egui::Vec2,
    column_width: f32,
    stroke: egui::Stroke,
    fill: egui::Color32,
    text_color: egui::Color32,
    body_size: f32,
    is_header: bool,
    cx: &mut PreviewCtx<'_>,
    row_index: &mut usize,
) {
    let placeholder_fill = cx.color(cx.theme.inline_code_bg);
    // 先排版再分配高度：同一行的格子统一取最高的那一格
    let mut laid_out: Vec<(Vec<Atom>, FlowLayout)> = Vec::with_capacity(cells.len());
    let mut row_height = body_size * 1.5;
    for cell in cells {
        let mut atoms = Vec::new();
        flatten_inlines(ui, cell, cx, body_size, text_color, is_header, &mut atoms);
        let flow = layout_flow(&atoms, inner_width);
        row_height = row_height.max(flow.height + padding.y * 2.0);
        laid_out.push((atoms, flow));
    }
    let total_width = column_width * cells.len() as f32 + (cells.len() as f32 + 1.0);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(total_width.max(column_width), row_height),
        egui::Sense::hover(),
    );
    let painter = ui.painter().with_clip_rect(rect);
    if fill != egui::Color32::TRANSPARENT {
        painter.rect_filled(rect, 0.0, fill);
    }
    for (column, (atoms, flow)) in laid_out.iter().enumerate() {
        let cell_rect = egui::Rect::from_min_size(
            egui::pos2(rect.left() + column as f32 * column_width, rect.top()),
            egui::vec2(column_width, row_height),
        );
        painter.rect_stroke(
            cell_rect,
            0.0,
            stroke,
            egui::StrokeKind::Inside,
        );
        let align = aligns.get(column).copied().unwrap_or(Align::None);
        let offset_x = match align {
            Align::Center => ((cell_rect.width() - flow.width) * 0.5).max(0.0),
            Align::Right => (cell_rect.width() - flow.width - padding.x).max(0.0),
            _ => 0.0,
        };
        // 垂直居中：同一行里有的格子是文字、有的是高公式，居中才不会显得"文字往上跑"
        let offset_y = ((cell_rect.height() - flow.height) * 0.5).max(padding.y * 0.5);
        let origin = egui::pos2(
            cell_rect.left() + padding.x + offset_x,
            cell_rect.top() + offset_y,
        );
        paint_flow(&painter, atoms, flow, origin, placeholder_fill);
    }
    let _ = row_index;
}

// ---------------------------------------------------------------------------
// 行内排版：文本片段 + 位图原子，按基线对齐、按宽度折行
// ---------------------------------------------------------------------------

struct TextAtom {
    galley: Arc<egui::Galley>,
}

enum AtomKind {
    Text(TextAtom),
    /// 只测尺寸时的公式占位：尺寸真实、不生成纹理
    Placeholder { size: egui::Vec2, ascent: f32 },
    Bitmap {
        texture: egui::TextureHandle,
        size: egui::Vec2,
        /// 基线到图片顶部的距离（点）
        ascent: f32,
    },
    Break,
}

struct Atom {
    kind: AtomKind,
    /// 所属链接（若有）
    link: Option<String>,
}

impl Atom {
    fn size(&self) -> egui::Vec2 {
        match &self.kind {
            AtomKind::Text(text) => text.galley.size(),
            AtomKind::Placeholder { size, .. } => *size,
            AtomKind::Bitmap { size, .. } => *size,
            AtomKind::Break => egui::Vec2::ZERO,
        }
    }

    fn ascent(&self) -> f32 {
        match &self.kind {
            AtomKind::Text(text) => text.galley.size().y * 0.8,
            AtomKind::Placeholder { ascent, .. } => *ascent,
            AtomKind::Bitmap { ascent, .. } => *ascent,
            AtomKind::Break => 0.0,
        }
    }

    fn is_whitespace(&self) -> bool {
        match &self.kind {
            AtomKind::Text(text) => text
                .galley
                .text()
                .chars()
                .all(|c| c == ' ' || c == '\t' || c == '\u{3000}'),
            _ => false,
        }
    }
}

struct FlowItem {
    atom_index: usize,
    /// 原子左上角在流内的坐标
    pos: egui::Pos2,
}

struct FlowLayout {
    items: Vec<FlowItem>,
    height: f32,
    width: f32,
}

struct FlowBuilder {
    items: Vec<FlowItem>,
    y: f32,
    ascent: f32,
    descent: f32,
    pending: Vec<(usize, f32)>,
    width: f32,
}

impl FlowBuilder {
    fn flush(&mut self, atoms: &[Atom]) {
        if self.pending.is_empty() {
            return;
        }
        for (index, x) in self.pending.drain(..) {
            let ascent = atoms[index].ascent();
            self.items.push(FlowItem {
                atom_index: index,
                pos: egui::pos2(x, self.y + (self.ascent - ascent).max(0.0)),
            });
        }
        self.y += self.ascent + self.descent;
        self.ascent = 0.0;
        self.descent = 0.0;
    }
}

fn layout_flow(atoms: &[Atom], max_width: f32) -> FlowLayout {
    let mut builder = FlowBuilder {
        items: Vec::new(),
        y: 0.0,
        ascent: 0.0,
        descent: 0.0,
        pending: Vec::new(),
        width: 0.0,
    };
    let mut x = 0.0f32;
    for (index, atom) in atoms.iter().enumerate() {
        if matches!(atom.kind, AtomKind::Break) {
            builder.flush(atoms);
            x = 0.0;
            continue;
        }
        // 行首的空白直接吞掉（避免折行后行首出现空格）
        if builder.pending.is_empty() && atom.is_whitespace() {
            continue;
        }
        let size = atom.size();
        if x + size.x > max_width && !builder.pending.is_empty() {
            builder.flush(atoms);
            x = 0.0;
            if atom.is_whitespace() {
                continue;
            }
        }
        builder.pending.push((index, x));
        x += size.x;
        builder.width = builder.width.max(x);
        builder.ascent = builder.ascent.max(atom.ascent());
        builder.descent = builder.descent.max((size.y - atom.ascent()).max(0.0));
    }
    builder.flush(atoms);
    FlowLayout {
        items: builder.items,
        height: builder.y,
        width: builder.width,
    }
}

fn paint_flow(
    painter: &egui::Painter,
    atoms: &[Atom],
    flow: &FlowLayout,
    origin: egui::Pos2,
    placeholder_fill: egui::Color32,
) -> Vec<(egui::Rect, String)> {
    let mut links = Vec::new();
    for item in &flow.items {
        let atom = &atoms[item.atom_index];
        let pos = origin + item.pos.to_vec2();
        match &atom.kind {
            AtomKind::Text(text) => {
                painter.galley(pos, text.galley.clone(), egui::Color32::BLACK);
            }
            AtomKind::Bitmap {
                texture, size, ..
            } => {
                painter.image(
                    texture.id(),
                    egui::Rect::from_min_size(pos, *size),
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
            }
            AtomKind::Placeholder { size, .. } => {
                // 公式渲染中：画一块淡底占位（尺寸源自 KaTeX 排版，与真图一致）
                painter.rect_filled(
                    egui::Rect::from_min_size(pos, *size),
                    2.0,
                    placeholder_fill,
                );
            }
            AtomKind::Break => {}
        }
        if let Some(url) = &atom.link {
            links.push((egui::Rect::from_min_size(pos, atom.size()), url.clone()));
        }
    }
    links
}

/// 把行内序列展开成原子序列（公式/图片会在这里被光栅化成纹理）。
fn flatten_inlines(
    ui: &egui::Ui,
    inlines: &[Inline],
    cx: &mut PreviewCtx<'_>,
    size: f32,
    color: egui::Color32,
    strong: bool,
    out: &mut Vec<Atom>,
) {
    let mut links = Vec::new();
    flatten_inlines_inner(ui, inlines, cx, size, color, strong, None, out, &mut links);
}

#[allow(clippy::too_many_arguments)]
fn flatten_inlines_inner(
    ui: &egui::Ui,
    inlines: &[Inline],
    cx: &mut PreviewCtx<'_>,
    size: f32,
    color: egui::Color32,
    strong: bool,
    link: Option<&str>,
    out: &mut Vec<Atom>,
    links: &mut Vec<usize>,
) {
    let bold_family = egui::FontFamily::Name("bold".into());
    let base_font = if strong {
        egui::FontId::new(size, bold_family.clone())
    } else {
        egui::FontId::new(size, egui::FontFamily::Proportional)
    };
    let base = egui::TextFormat {
        font_id: base_font.clone(),
        color,
        ..Default::default()
    };

    for inline in inlines {
        match inline {
            Inline::Text(text) => {
                for chunk in chunk_text(text) {
                    push_text_atom(ui, &mut chunk.as_str(), &base, link, out, links);
                }
            }
            Inline::SoftBreak => {
                push_text_atom(ui, &mut " ", &base, link, out, links);
            }
            Inline::HardBreak => out.push(Atom {
                kind: AtomKind::Break,
                link: link.map(str::to_string),
            }),
            Inline::Code(code) => {
                let format = egui::TextFormat {
                    font_id: egui::FontId::monospace(size * 0.92),
                    color: cx.color(cx.theme.code_text),
                    background: cx.color(cx.theme.inline_code_bg),
                    expand_bg: 1.5,
                    ..Default::default()
                };
                for chunk in chunk_text(code) {
                    push_text_atom(ui, &mut chunk.as_str(), &format, link, out, links);
                }
            }
            Inline::Emph(children) => {
                let format = egui::TextFormat {
                    italics: true,
                    ..base.clone()
                };
                flatten_inlines_with_format(
                    ui, children, cx, size, color, strong, link, &format, out, links,
                );
            }
            Inline::Strong(children) => {
                flatten_inlines_inner(
                    ui,
                    children,
                    cx,
                    size,
                    color,
                    true,
                    link,
                    out,
                    links,
                );
            }
            Inline::Strike(children) => {
                let format = egui::TextFormat {
                    strikethrough: egui::Stroke::new(1.0, color),
                    ..base.clone()
                };
                flatten_inlines_with_format(
                    ui, children, cx, size, color, strong, link, &format, out, links,
                );
            }
            Inline::Link { url, children } => {
                let format = egui::TextFormat {
                    color: cx.color(cx.theme.link),
                    underline: egui::Stroke::new(1.0, cx.color(cx.theme.link)),
                    ..base.clone()
                };
                flatten_inlines_with_format(
                    ui,
                    children,
                    cx,
                    size,
                    color,
                    strong,
                    Some(url.as_str()),
                    &format,
                    out,
                    links,
                );
            }
            Inline::Image { url, alt, .. } if md_core::image::is_data_uri(url) => {
                // 行内出现的内嵌图片：能拿到尺寸就作为原子参与排版（按内容宽度限制）
                let limit = cx.width;
                let outcome = if cx.measuring {
                    None
                } else {
                    Some(cx.cache.image_uri(ui.ctx(), url))
                };
                let atom = match outcome {
                    Some(crate::assets::ImageOutcome::Ready(loaded)) => {
                        let mut size = loaded.size;
                        if size.x > limit && size.x > 0.0 {
                            size *= limit / size.x;
                        }
                        Some(AtomKind::Bitmap {
                            texture: loaded.texture.clone(),
                            size,
                            ascent: size.y,
                        })
                    }
                    Some(crate::assets::ImageOutcome::Pending { size }) => {
                        let mut size = size;
                        if size.x > limit && size.x > 0.0 {
                            size *= limit / size.x;
                        }
                        ui.ctx().request_repaint();
                        Some(AtomKind::Placeholder {
                            size,
                            ascent: size.y,
                        })
                    }
                    _ => None,
                };
                match atom {
                    Some(kind) => out.push(Atom {
                        kind,
                        link: link.map(str::to_string),
                    }),
                    None => {
                        let format = egui::TextFormat {
                            color: cx.color(cx.theme.muted),
                            ..base.clone()
                        };
                        for chunk in chunk_text(&format!("🖼 {alt}")) {
                            push_text_atom(ui, &mut chunk.as_str(), &format, link, out, links);
                        }
                    }
                }
            }
            Inline::Image { alt, .. } => {
                let format = egui::TextFormat {
                    color: cx.color(cx.theme.muted),
                    ..base.clone()
                };
                for chunk in chunk_text(&format!("🖼 {alt}")) {
                    push_text_atom(ui, &mut chunk.as_str(), &format, link, out, links);
                }
            }
            Inline::Math { tex, display } => {
                let ppp = ui.ctx().pixels_per_point();
                if cx.measuring {
                    // 测量阶段不算位图：直接取 KaTeX 的排版尺寸（em）换算成点
                    if let Some((w, h, depth)) = md_core::mathimg::measure(tex, *display) {
                        let em = cx.theme.math_px as f64;
                        out.push(Atom {
                            kind: AtomKind::Placeholder {
                                size: egui::vec2((w * em) as f32, ((h + depth) * em) as f32),
                                ascent: (h * em) as f32,
                            },
                            link: link.map(str::to_string),
                        });
                    }
                    continue;
                }
                match cx.cache.math_async(
                    ui.ctx(),
                    tex,
                    *display,
                    cx.theme.math_px * ppp,
                    cx.theme.text.tuple(),
                ) {
                    MathOutcome::Ready(loaded) => {
                        let ascent = loaded.baseline.unwrap_or(loaded.size.y * 0.5);
                        out.push(Atom {
                            kind: AtomKind::Bitmap {
                                texture: loaded.texture.clone(),
                                size: loaded.size,
                                ascent,
                            },
                            link: link.map(str::to_string),
                        });
                    }
                    // 渲染中：用 KaTeX 排版给出的精确尺寸占位，结果回来不会引起跳动
                    MathOutcome::Pending { size, ascent } => {
                        ui.ctx().request_repaint();
                        out.push(Atom {
                            kind: AtomKind::Placeholder { size, ascent },
                            link: link.map(str::to_string),
                        });
                    }
                    // `\left. \right.` 这类"看不见的分隔符"排出来就是空的，
                    // 这是正常结果，不该标成错误（旧版浏览器里同样是空白）
                    MathOutcome::Failed(err) if err.contains("公式为空") => {}
                    MathOutcome::Failed(err) => {
                        let format = egui::TextFormat {
                            color: cx.color(cx.theme.error),
                            ..base.clone()
                        };
                        for chunk in chunk_text(&format!("〔{err}〕")) {
                            push_text_atom(ui, &mut chunk.as_str(), &format, link, out, links);
                        }
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn flatten_inlines_with_format(
    ui: &egui::Ui,
    inlines: &[Inline],
    cx: &mut PreviewCtx<'_>,
    size: f32,
    color: egui::Color32,
    strong: bool,
    link: Option<&str>,
    format: &egui::TextFormat,
    out: &mut Vec<Atom>,
    links: &mut Vec<usize>,
) {
    for inline in inlines {
        match inline {
            Inline::Text(text) => {
                for chunk in chunk_text(text) {
                    push_text_atom(ui, &mut chunk.as_str(), format, link, out, links);
                }
            }
            Inline::SoftBreak => push_text_atom(ui, &mut " ", format, link, out, links),
            Inline::HardBreak => out.push(Atom {
                kind: AtomKind::Break,
                link: link.map(str::to_string),
            }),
            Inline::Code(code) => {
                let code_format = egui::TextFormat {
                    font_id: egui::FontId::monospace(size * 0.92),
                    color: cx.color(cx.theme.code_text),
                    background: cx.color(cx.theme.inline_code_bg),
                    expand_bg: 1.5,
                    ..format.clone()
                };
                for chunk in chunk_text(code) {
                    push_text_atom(ui, &mut chunk.as_str(), &code_format, link, out, links);
                }
            }
            other => {
                // 其余行内类型（强调/链接/公式…）回到通用路径处理
                flatten_inlines_inner(
                    ui,
                    std::slice::from_ref(other),
                    cx,
                    size,
                    color,
                    strong,
                    link,
                    out,
                    links,
                );
            }
        }
    }
}

fn push_text_atom(
    ui: &egui::Ui,
    text: &mut &str,
    format: &egui::TextFormat,
    link: Option<&str>,
    out: &mut Vec<Atom>,
    links: &mut Vec<usize>,
) {
    if text.is_empty() {
        return;
    }
    let mut job = egui::text::LayoutJob::default();
    job.wrap = egui::text::TextWrapping::no_max_width();
    job.append(text, 0.0, format.clone());
    let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
    if link.is_some() {
        links.push(out.len());
    }
    out.push(Atom {
        kind: AtomKind::Text(TextAtom { galley }),
        link: link.map(str::to_string),
    });
}

/// 把文本切成可折行的最小单位：ASCII 词一组、CJK/符号逐字。
fn chunk_text(text: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_is_space = false;
    let mut current_is_ascii_word = false;
    for ch in text.chars() {
        let is_space = ch == ' ' || ch == '\t';
        let is_ascii_word = ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.';
        // 中日韩等非 ASCII 字符：逐字成块（任意位置都能折行）
        if !ch.is_ascii() && !is_space {
            if !current.is_empty() {
                chunks.push(std::mem::take(&mut current));
            }
            chunks.push(ch.to_string());
            current_is_space = false;
            current_is_ascii_word = false;
            continue;
        }
        if current.is_empty() {
            current.push(ch);
            current_is_space = is_space;
            current_is_ascii_word = is_ascii_word;
            continue;
        }
        let same = (is_space && current_is_space)
            || (is_ascii_word && current_is_ascii_word)
            || (!is_space && !is_ascii_word && !current_is_space && !current_is_ascii_word);
        if same {
            current.push(ch);
        } else {
            chunks.push(std::mem::take(&mut current));
            current.push(ch);
            current_is_space = is_space;
            current_is_ascii_word = is_ascii_word;
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// 段落：纯文本走 Label（可选中复制），含公式/图片时走自绘排版（基线对齐）。
fn paragraph_with(
    ui: &mut egui::Ui,
    inlines: &[Inline],
    cx: &mut PreviewCtx<'_>,
    color: egui::Color32,
    strong: bool,
    max_width: Option<f32>,
) {
    let size = cx.body_size();
    let width = max_width.unwrap_or_else(|| cx.content_width(ui));
    let mut atoms = Vec::new();
    flatten_inlines(ui, inlines, cx, size, color, strong, &mut atoms);
    let has_bitmap = atoms
        .iter()
        .any(|atom| matches!(atom.kind, AtomKind::Bitmap { .. }));
    let has_break = atoms
        .iter()
        .any(|atom| matches!(atom.kind, AtomKind::Break));
    // 段里有公式就必须走自绘排版：哪怕公式排出来是空的（`\left. \right.`），
    // 也不能退回 Label 路径把 `$…$` 原样显示出来
    let has_math = inlines_have_math(inlines);

    if !has_bitmap && !has_break && !has_math {
        // 纯文本：用 Label 渲染，保留选中/复制
        let mut links = Vec::new();
        let job = build_job(inlines, cx, size, color, strong, width, &mut links);
        let response = ui.add(egui::Label::new(job.clone()).selectable(true));
        handle_links(ui, &response, job, links);
        return;
    }

    let flow = layout_flow(&atoms, width);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, flow.height), egui::Sense::click());
    let painter = ui.painter().with_clip_rect(rect);
    let links = paint_flow(&painter, &atoms, &flow, rect.min, cx.color(cx.theme.inline_code_bg));
    handle_link_rects(ui, &response, &links);
}


/// 递归判断行内序列里有没有公式。
fn inlines_have_math(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inline| match inline {
        Inline::Math { .. } => true,
        Inline::Emph(children)
        | Inline::Strong(children)
        | Inline::Strike(children)
        | Inline::Link { children, .. } => inlines_have_math(children),
        _ => false,
    })
}

fn handle_link_rects(ui: &egui::Ui, response: &egui::Response, links: &[(egui::Rect, String)]) {
    if links.is_empty() || !response.clicked() {
        return;
    }
    let Some(pos) = response.interact_pointer_pos() else {
        return;
    };
    for (rect, url) in links {
        if rect.contains(pos) {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            return;
        }
    }
}

// ---------------------------------------------------------------------------
// 公式块 / 图表 / 代码块 / 图片
// ---------------------------------------------------------------------------

fn math_block_ui(ui: &mut egui::Ui, tex: &str, display: bool, cx: &mut PreviewCtx<'_>) {
    if cx.measuring {
        let em = cx.theme.math_px as f64;
        let (width_em, height_em) = match md_core::mathimg::measure(tex, display) {
            Some((w, h, depth)) => (w, h + depth),
            None => (1.0, 1.2),
        };
        let available = cx.content_width(ui);
        let size = egui::vec2((width_em * em) as f32, (height_em * em) as f32);
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(available, size.y + 6.0), egui::Sense::hover());
        let _ = rect;
        return;
    }
    let ppp = ui.ctx().pixels_per_point();
    match cx
        .cache
        .math_async(ui.ctx(), tex, display, cx.theme.math_px * ppp, cx.theme.text.tuple())
    {
        MathOutcome::Ready(loaded) => {
            let available = cx.content_width(ui);
            let mut size = loaded.size;
            if size.x > available && size.x > 0.0 {
                size *= available / size.x;
            }
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(available, size.y + 6.0), egui::Sense::hover());
            let x = rect.left() + ((available - size.x) * 0.5).max(0.0);
            let image_rect = egui::Rect::from_min_size(egui::pos2(x, rect.top() + 3.0), size);
            ui.painter().image(
                loaded.texture.id(),
                image_rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        MathOutcome::Pending { size, .. } => {
            // 渲染中：占位高度用 KaTeX 排版的真实高度，结果回来后块高不变
            ui.ctx().request_repaint();
            let available = cx.content_width(ui);
            let mut size = size;
            if size.x > available && size.x > 0.0 {
                size *= available / size.x;
            }
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(available, size.y + 6.0), egui::Sense::hover());
            let x = rect.left() + ((available - size.x) * 0.5).max(0.0);
            let placeholder =
                egui::Rect::from_min_size(egui::pos2(x, rect.top() + 3.0), size);
            ui.painter()
                .rect_filled(placeholder, 3.0, cx.color(cx.theme.inline_code_bg));
        }
        MathOutcome::Failed(err) => error_block(ui, "公式", &err, tex, cx),
    }
}

fn diagram_ui(ui: &mut egui::Ui, kind: DiagramKind, source: &str, cx: &mut PreviewCtx<'_>) {
    let ppp = ui.ctx().pixels_per_point();
    let available = cx.content_width(ui);

    // 统一按「占位 → 贴图」两段走：占位高度在 Pending 与 Ready 时完全一致，
    // 所以图出来的时候块不会跳（极坐标图的光栅化在后台线程做）
    let (size, texture) = match cx.cache.diagram_async(ui.ctx(), kind, source, ppp) {
        DiagramOutcome::Ready(loaded) => (loaded.size, Some(loaded.texture)),
        DiagramOutcome::Pending { size } => (size, None),
        DiagramOutcome::Failed(err) => return error_block(ui, kind.as_str(), &err, source, cx),
    };
    let mut size = size;
    if size.x > available && size.x > 0.0 {
        size *= available / size.x;
    }
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(available, size.y + 8.0), egui::Sense::hover());
    let x = rect.left() + ((available - size.x) * 0.5).max(0.0);
    let image_rect = egui::Rect::from_min_size(egui::pos2(x, rect.top() + 4.0), size);
    match texture {
        Some(texture) => {
            ui.painter().image(
                texture.id(),
                image_rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        // 还没画好：留白占位（尺寸已定，不会跳），下一帧换图
        None => {
            let (r, g, b) = cx.theme.code_bg.tuple();
            ui.painter()
                .rect_filled(image_rect, 0.0, egui::Color32::from_rgb(r, g, b));
            ui.ctx().request_repaint();
        }
    }
}

fn code_block_ui(ui: &mut egui::Ui, code: &str, lang: Option<&str>, cx: &mut PreviewCtx<'_>) {
    let size = cx.theme.code_px;
    // 高亮结果按 (内容, 语言) 缓存：否则每个代码块每帧都要重跑 syntect
    let lines = cx.cache.code_spans(code, lang);
    let mut job = egui::text::LayoutJob::default();
    // 按预览宽度折行：预览区通常较窄，硬折行比横向滚动更实用，也避免被裁掉
    job.wrap = egui::text::TextWrapping {
        max_width: (cx.content_width(ui) - 32.0).max(80.0),
        break_anywhere: true,
        ..Default::default()
    };
    for line in lines.iter() {
        for span in line.iter() {
            job.append(
                &span.text,
                0.0,
                egui::TextFormat {
                    font_id: egui::FontId::monospace(size),
                    color: egui::Color32::from_rgb(span.color.0, span.color.1, span.color.2),
                    ..Default::default()
                },
            );
        }
        job.append(
            "\n",
            0.0,
            egui::TextFormat {
                font_id: egui::FontId::monospace(size),
                color: cx.color(cx.theme.code_text),
                ..Default::default()
            },
        );
    }
    let gutter = match lang {
        Some(lang) => highlight::display_lang(Some(lang)),
        None => "text".to_string(),
    };
    egui::Frame::new()
        .fill(cx.color(cx.theme.code_bg))
        .inner_margin(egui::Margin::symmetric(12, 8))
        .corner_radius(egui::CornerRadius::same(6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(gutter)
                        .size(size * 0.8)
                        .color(cx.color(cx.theme.muted)),
                );
            });
            ui.add(egui::Label::new(job).selectable(true));
        });
    ui.add_space(2.0);
}

/// 内嵌 `data:` 图片（base64）的块级绘制。
fn image_uri_ui(ui: &mut egui::Ui, url: &str, title: &str, alt: &str, cx: &mut PreviewCtx<'_>) {
    let available = cx.content_width(ui);
    match cx.cache.image_uri(ui.ctx(), url) {
        crate::assets::ImageOutcome::Ready(loaded) => {
            let mut size = loaded.size;
            if size.x > available && size.x > 0.0 {
                size *= available / size.x;
            }
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            ui.painter().image(
                loaded.texture.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
            if !title.is_empty() {
                ui.label(
                    egui::RichText::new(title)
                        .size(cx.theme.body_px * 0.8)
                        .color(cx.color(cx.theme.muted)),
                );
            }
        }
        crate::assets::ImageOutcome::Pending { size } => {
            // 占位框尺寸来自图片头，是真图落地后的尺寸，所以换图时不会跳动
            let mut size = size;
            if size.x > available && size.x > 0.0 {
                size *= available / size.x;
            }
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, 4.0, egui::Color32::from_gray(0xf0));
            painter.rect_stroke(
                rect,
                4.0,
                egui::Stroke::new(1.0, egui::Color32::from_gray(0xd0)),
                egui::StrokeKind::Inside,
            );
            if !alt.is_empty() {
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    alt,
                    egui::FontId::proportional(13.0),
                    egui::Color32::from_gray(0x88),
                );
            }
            ui.ctx().request_repaint();
        }
        crate::assets::ImageOutcome::Failed(err) => {
            ui.label(
                egui::RichText::new(format!("🖼 内嵌图片解码失败：{err}"))
                    .color(cx.color(cx.theme.error))
                    .size(cx.theme.body_px * 0.9),
            );
        }
    }
}

fn image_block_ui(ui: &mut egui::Ui, url: &str, title: &str, alt: &str, cx: &mut PreviewCtx<'_>) {
    let is_remote = url.starts_with("http://") || url.starts_with("https://");
    if is_remote {
        // 原生渲染不发起网络请求：给出明确提示，避免看起来像"什么都没画"
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("🖼 {alt}"))
                    .color(cx.color(cx.theme.muted))
                    .size(cx.theme.body_px * 0.95),
            );
            ui.label(
                egui::RichText::new("（网络图片未加载）")
                    .color(cx.color(cx.theme.muted))
                    .size(cx.theme.body_px * 0.8),
            );
            ui.hyperlink_to("打开链接", url);
        });
        return;
    }
    if md_core::image::is_data_uri(url) {
        image_uri_ui(ui, url, title, alt, cx);
        return;
    }
    let path = resolve_path(cx.base_dir.as_deref(), url);
    match cx.cache.image_file(ui.ctx(), &path) {
        Ok(loaded) => {
            let available = cx.content_width(ui);
            let mut size = loaded.size;
            if size.x > available && size.x > 0.0 {
                size *= available / size.x;
            }
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            ui.painter().image(
                loaded.texture.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
            if !title.is_empty() {
                ui.label(
                    egui::RichText::new(title)
                        .size(cx.theme.body_px * 0.8)
                        .color(cx.color(cx.theme.muted)),
                );
            }
        }
        Err(err) => error_block(ui, "图片", &err, url, cx),
    }
}

fn resolve_path(base_dir: Option<&Path>, url: &str) -> PathBuf {
    let raw = url.trim_start_matches("file://");
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        return path;
    }
    match base_dir {
        Some(dir) => dir.join(path),
        None => path,
    }
}

/// 提示块：不支持的语法 / 解析失败在这里显性化（不崩、不静默，也不做得像系统报错）。
fn error_block(ui: &mut egui::Ui, kind: &str, err: &str, source: &str, cx: &mut PreviewCtx<'_>) {
    let first_line = err.lines().next().unwrap_or(err);
    egui::Frame::new()
        .fill(cx.color(md_core::Rgb(0xfa, 0xf7, 0xf2)))
        .stroke(egui::Stroke::new(1.0, cx.color(md_core::Rgb(0xe4, 0xd6, 0xc3))))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .corner_radius(egui::CornerRadius::same(4))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(format!("{kind} 未能渲染"))
                    .color(cx.color(md_core::Rgb(0x8a, 0x6d, 0x3b)))
                    .size(cx.theme.body_px * 0.9),
            );
            ui.label(
                egui::RichText::new(first_line)
                    .color(cx.color(cx.theme.muted))
                    .size(cx.theme.body_px * 0.82),
            );
            ui.label(
                egui::RichText::new(source.trim())
                    .monospace()
                    .color(cx.color(cx.theme.muted))
                    .size(cx.theme.code_px * 0.85),
            );
        });
    ui.add_space(2.0);
}

// ---------------------------------------------------------------------------
// 纯文本段落的 LayoutJob 路径（保留可选中）
// ---------------------------------------------------------------------------

struct LinkHit {
    url: String,
    start_byte: usize,
    end_byte: usize,
}

fn build_job(
    inlines: &[Inline],
    cx: &PreviewCtx<'_>,
    size: f32,
    color: egui::Color32,
    strong: bool,
    wrap_width: f32,
    links: &mut Vec<LinkHit>,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap = egui::text::TextWrapping {
        max_width: wrap_width,
        break_anywhere: true,
        ..Default::default()
    };
    let bold_family = egui::FontFamily::Name("bold".into());
    let base = egui::TextFormat {
        font_id: egui::FontId::new(
            size,
            if strong {
                bold_family.clone()
            } else {
                egui::FontFamily::Proportional
            },
        ),
        color,
        ..Default::default()
    };
    push_job_inlines(&mut job, inlines, cx, size, color, strong, &base, links);
    job
}

#[allow(clippy::too_many_arguments)]
fn push_job_inlines(
    job: &mut egui::text::LayoutJob,
    inlines: &[Inline],
    cx: &PreviewCtx<'_>,
    size: f32,
    color: egui::Color32,
    strong: bool,
    base: &egui::TextFormat,
    links: &mut Vec<LinkHit>,
) {
    let bold_family = egui::FontFamily::Name("bold".into());
    for inline in inlines {
        match inline {
            Inline::Text(text) => job.append(text, 0.0, base.clone()),
            Inline::SoftBreak => job.append(" ", 0.0, base.clone()),
            Inline::HardBreak => job.append("\n", 0.0, base.clone()),
            Inline::Code(code) => job.append(
                code,
                0.0,
                egui::TextFormat {
                    font_id: egui::FontId::monospace(size * 0.92),
                    color: cx.color(cx.theme.code_text),
                    background: cx.color(cx.theme.inline_code_bg),
                    expand_bg: 1.5,
                    ..Default::default()
                },
            ),
            Inline::Emph(children) => {
                let format = egui::TextFormat {
                    italics: true,
                    ..base.clone()
                };
                push_job_inlines(job, children, cx, size, color, strong, &format, links);
            }
            Inline::Strong(children) => {
                let format = egui::TextFormat {
                    font_id: egui::FontId::new(size, bold_family.clone()),
                    color,
                    ..Default::default()
                };
                push_job_inlines(job, children, cx, size, color, true, &format, links);
            }
            Inline::Strike(children) => {
                let format = egui::TextFormat {
                    strikethrough: egui::Stroke::new(1.0, color),
                    ..base.clone()
                };
                push_job_inlines(job, children, cx, size, color, strong, &format, links);
            }
            Inline::Link { url, children } => {
                let start_byte = job.text.len();
                let format = egui::TextFormat {
                    color: cx.color(cx.theme.link),
                    underline: egui::Stroke::new(1.0, cx.color(cx.theme.link)),
                    ..base.clone()
                };
                push_job_inlines(job, children, cx, size, color, strong, &format, links);
                links.push(LinkHit {
                    url: url.clone(),
                    start_byte,
                    end_byte: job.text.len(),
                });
            }
            Inline::Image { alt, .. } => job.append(
                &format!("🖼 {alt}"),
                0.0,
                egui::TextFormat {
                    color: cx.color(cx.theme.muted),
                    ..base.clone()
                },
            ),
            Inline::Math { tex, .. } => job.append(
                &format!(" ${tex}$ "),
                0.0,
                egui::TextFormat {
                    color: cx.color(cx.theme.code_text),
                    ..base.clone()
                },
            ),
        }
    }
}

/// 让纯文本段落里的链接可以点开（命中检测基于 galley 的字符位置）。
fn handle_links(
    ui: &mut egui::Ui,
    response: &egui::Response,
    job: egui::text::LayoutJob,
    links: Vec<LinkHit>,
) {
    if links.is_empty() || !response.clicked() {
        return;
    }
    let Some(pos) = response.interact_pointer_pos() else {
        return;
    };
    let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
    let origin = response.rect.min;
    for link in links {
        let start_char = job_char_index(link.start_byte, galley.text());
        let end_char = job_char_index(link.end_byte, galley.text());
        let start = galley.pos_from_cursor(epaint_cursor(start_char));
        let end = galley.pos_from_cursor(epaint_cursor(end_char));
        let rect = egui::Rect::from_min_max(
            origin + start.left_top().to_vec2(),
            origin + egui::pos2(end.right(), end.bottom()).to_vec2(),
        )
        .expand2(egui::vec2(0.0, 2.0));
        if rect.contains(pos) {
            ui.ctx().open_url(egui::OpenUrl::new_tab(&link.url));
            return;
        }
    }
}

fn job_char_index(byte: usize, text: &str) -> usize {
    if byte >= text.len() {
        return text.chars().count();
    }
    text[..byte].chars().count()
}

fn epaint_cursor(char_index: usize) -> egui::text::CCursor {
    egui::text::CCursor::new(char_index)
}

/// 把 HTML 片段剥成纯文本（原始 HTML 块用：不自绘任意 HTML，但别把标签当正文显示）。
fn strip_html(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut tag = String::new();
    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' => {
                in_tag = false;
                let name: String = tag
                    .trim_start_matches('/')
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric())
                    .collect::<String>()
                    .to_ascii_lowercase();
                // 换行/块级标签 → 真正的换行，其它标签直接丢弃
                if matches!(
                    name.as_str(),
                    "br" | "p" | "div" | "tr" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
                ) {
                    out.push('\n');
                }
            }
            _ if in_tag => tag.push(ch),
            _ => out.push(ch),
        }
    }
    let text = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    // 去掉整行空白
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    fn theme() -> Theme {
        Theme::default()
    }

    /// 估算高度必须对每类块都给出有限且非零的值，否则虚拟化会把块叠在一起。
    #[test]
    fn estimates_are_positive_and_finite() {
        let blocks = vec![
            Block::Heading {
                level: 1,
                inlines: vec![Inline::Text("标题".into())],
            },
            Block::Paragraph {
                inlines: vec![Inline::Text("中文段落，用来验证估算。".repeat(20))],
            },
            Block::Code {
                lang: Some("rust".into()),
                code: (0..30).map(|i| format!("let x{i} = {i};\n")).collect(),
            },
            Block::Quote {
                blocks: vec![Block::Paragraph {
                    inlines: vec![Inline::Text("引用".into())],
                }],
            },
            Block::Table {
                aligns: vec![Align::Left, Align::Right],
                header: vec![vec![Inline::Text("甲".into())], vec![Inline::Text("乙".into())]],
                rows: vec![vec![vec![Inline::Text("1".into())], vec![Inline::Text("2".into())]]],
            },
            Block::Math {
                tex: "a^2+b^2=c^2".into(),
                display: true,
            },
            Block::Rule,
        ];
        for block in &blocks {
            let height = estimate_height(block, &theme(), 900.0);
            assert!(height.is_finite() && height > 0.0, "估算高度异常: {height}");
        }
    }

    /// 长文本的估算应当比短文本高（提示估算确实参考了行数）。
    #[test]
    fn longer_paragraph_estimates_taller() {
        let short = Block::Paragraph {
            inlines: vec![Inline::Text("短".into())],
        };
        let long = Block::Paragraph {
            inlines: vec![Inline::Text("长".repeat(2000))],
        };
        assert!(
            estimate_height(&long, &theme(), 800.0) > estimate_height(&short, &theme(), 800.0)
        );
    }

    /// 二分查找：偏移量落在最后一个块之后时不能越界。
    #[test]
    fn block_at_clamps_to_last_block() {
        let mut cache = LayoutCache::default();
        cache.heights = vec![10.0, 20.0, 30.0];
        cache.measured = vec![true; 3];
        cache.offsets = vec![0.0, 10.0, 30.0, 60.0];
        cache.total = 60.0;
        assert_eq!(cache.block_at(0.0), 0);
        assert_eq!(cache.block_at(15.0), 1);
        assert_eq!(cache.block_at(45.0), 2);
        assert_eq!(cache.block_at(1.0e6), 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_mixed_cjk_and_ascii() {
        let chunks = chunk_text("中文 Rust 代码");
        assert_eq!(chunks, vec!["中", "文", " ", "Rust", " ", "代", "码"]);
    }

    /// 同一行里"文字 + 公式"必须共用一条基线（这是用户反馈的第 2 条问题）。
    #[test]
    fn text_and_bitmap_share_baseline() {
        let ctx = egui::Context::default();
        let text = ctx.fonts_mut(|fonts| {
            let mut job = egui::text::LayoutJob::default();
            job.wrap = egui::text::TextWrapping::no_max_width();
            job.append(
                "文字",
                0.0,
                egui::TextFormat {
                    font_id: egui::FontId::proportional(16.0),
                    color: egui::Color32::BLACK,
                    ..Default::default()
                },
            );
            fonts.layout_job(job)
        });
        let texture = ctx.load_texture(
            "t",
            egui::ColorImage::filled([4, 30], egui::Color32::BLACK),
            egui::TextureOptions::NEAREST,
        );
        let atoms = vec![
            Atom {
                kind: AtomKind::Text(TextAtom {
                    galley: text.clone(),
                }),
                link: None,
            },
            Atom {
                kind: AtomKind::Bitmap {
                    texture,
                    size: egui::vec2(30.0, 30.0),
                    // 公式基线在图片内部 22pt 处
                    ascent: 22.0,
                },
                link: None,
            },
        ];
        let flow = layout_flow(&atoms, 400.0);
        assert_eq!(flow.items.len(), 2);
        let text_baseline = flow.items[0].pos.y + atoms[0].ascent();
        let math_baseline = flow.items[1].pos.y + atoms[1].ascent();
        assert!(
            (text_baseline - math_baseline).abs() < 0.01,
            "文字基线 {} 与公式基线 {} 不一致",
            text_baseline,
            math_baseline
        );
        // 行高必须容纳两者，不能把公式裁掉
        assert!(flow.height >= 30.0);
    }

    /// 折行后每行宽度都不超过可用宽度（表格格子里尤其重要）。
    #[test]
    fn wraps_within_available_width() {
        let ctx = egui::Context::default();
        let mut atoms = Vec::new();
        for _ in 0..40 {
            let galley = ctx.fonts_mut(|fonts| {
                let mut job = egui::text::LayoutJob::default();
                job.wrap = egui::text::TextWrapping::no_max_width();
                job.append(
                    "汉字",
                    0.0,
                    egui::TextFormat {
                        font_id: egui::FontId::proportional(16.0),
                        color: egui::Color32::BLACK,
                        ..Default::default()
                    },
                );
                fonts.layout_job(job)
            });
            atoms.push(Atom {
                kind: AtomKind::Text(TextAtom { galley }),
                link: None,
            });
        }
        let flow = layout_flow(&atoms, 100.0);
        assert!(flow.width <= 100.0, "行宽 {} 超限", flow.width);
        let lines = flow
            .items
            .iter()
            .map(|item| item.pos.y.round() as i32)
            .collect::<std::collections::BTreeSet<_>>();
        assert!(lines.len() > 3, "应当折成多行，实际只有 {} 行", lines.len());
    }

    #[test]
    fn strips_html_tags() {
        assert_eq!(strip_html("<div align=\"center\">你好<br/>世界</div>"), "你好\n世界");
        assert_eq!(strip_html("<div><img src=\"a.png\"></div>"), "");
    }
}

#[cfg(test)]
mod rebase_tests {
    use super::*;

    fn theme() -> Theme {
        Theme::default()
    }

    fn md(paragraphs: usize) -> String {
        (0..paragraphs)
            .map(|index| format!("第 {index} 段：一些用于测量高度的中文内容。\n"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// 把所有块"假装已经量过"，高度设成可辨识的值
    fn fill_measured(cache: &mut LayoutCache) {
        for index in 0..cache.heights.len() {
            cache.heights[index] = 100.0 + index as f32;
            cache.measured[index] = true;
        }
        cache.reindex();
    }

    #[test]
    fn editing_one_block_only_invalidates_that_block() {
        let before = md(30);
        let blocks = md_core::parse(&before);
        let mut cache = LayoutCache::default();
        cache.reset(&blocks, &theme(), 800.0, 1);
        fill_measured(&mut cache);
        let total_before = cache.total;

        let after = before.replace("第 10 段", "第 10 段（改过）");
        let blocks2 = md_core::parse(&after);
        cache.rebase(&blocks2, &theme(), 800.0, 2);

        let unmeasured = cache.measured.iter().filter(|done| !**done).count();
        assert_eq!(unmeasured, 1, "只有被改动的块需要重新测量");
        assert!(
            (cache.heights[0] - 100.0).abs() < 0.01,
            "前面的块高度应当原样保留"
        );
        assert!(
            (cache.heights[29] - 129.0).abs() < 0.01,
            "后面的块高度也应当保留"
        );
        // 总量变化只来自那一块（估算值 vs 原值），不应整篇重置成估算值
        cache.reindex();
        assert!(
            (cache.total - total_before).abs() < 400.0,
            "总高度不应整篇跳变：{} vs {}",
            cache.total,
            total_before
        );
    }

    #[test]
    fn appending_a_block_keeps_existing_measurements() {
        let before = md(20);
        let blocks = md_core::parse(&before);
        let mut cache = LayoutCache::default();
        cache.reset(&blocks, &theme(), 800.0, 1);
        fill_measured(&mut cache);

        let after = format!("{before}\n尾部新增的一段\n");
        let blocks2 = md_core::parse(&after);
        assert_eq!(blocks2.len(), 21, "应当多出一个块");
        cache.rebase(&blocks2, &theme(), 800.0, 2);
        let unmeasured = cache.measured.iter().filter(|done| !**done).count();
        assert_eq!(unmeasured, 1, "只有新增的那一块需要测量");
    }

    #[test]
    fn width_change_forces_full_remeasure() {
        let blocks = md_core::parse(&md(10));
        let mut cache = LayoutCache::default();
        cache.reset(&blocks, &theme(), 800.0, 1);
        fill_measured(&mut cache);
        // 宽度变了，高度全部作废
        cache.reset(&blocks, &theme(), 500.0, 2);
        assert!(cache.measured.iter().all(|done| !done));
    }

    #[test]
    fn deleting_the_only_changed_block_still_works() {
        let before = md(8);
        let blocks = md_core::parse(&before);
        let mut cache = LayoutCache::default();
        cache.reset(&blocks, &theme(), 800.0, 1);
        fill_measured(&mut cache);
        let after = before.replace("第 3 段：一些用于测量高度的中文内容。\n", "");
        let blocks2 = md_core::parse(&after);
        cache.rebase(&blocks2, &theme(), 800.0, 2);
        assert_eq!(cache.heights.len(), blocks2.len());
        assert!(cache.heights.iter().all(|height| height.is_finite()));
    }
}
