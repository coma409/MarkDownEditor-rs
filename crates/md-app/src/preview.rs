//! 原生预览渲染器：把 [`md_core::Block`] 直接画成 egui 控件。
//!
//! 这是"零 WebView"的关键一环：没有 HTML、没有 CSS、没有浏览器排版，
//! 标题/段落/列表/引用/表格/代码/图片/公式/图表全部由 egui 的绘制指令完成。

use std::path::{Path, PathBuf};

use eframe::egui;
use md_core::highlight;
use md_core::theme::Theme;
use md_core::{Align, Block, DiagramKind, Inline, ListItem, code_lang};

use crate::assets::AssetCache;

/// 渲染一行所需的上下文（借用，避免与 App 的可变借用打架）。
pub struct PreviewCtx<'a> {
    pub theme: &'a Theme,
    pub cache: &'a mut AssetCache,
    pub base_dir: Option<PathBuf>,
    /// 预览区内容宽度（点）。由调用方给定，避免 ScrollArea 内部宽度语义摇摆。
    pub width: f32,
}

impl PreviewCtx<'_> {
    fn color(&self, rgb: md_core::Rgb) -> egui::Color32 {
        egui::Color32::from_rgb(rgb.0, rgb.1, rgb.2)
    }

    fn body_size(&self) -> f32 {
        self.theme.body_px
    }
}

/// 渲染整份文档。
pub fn show(ui: &mut egui::Ui, blocks: &[Block], cx: &mut PreviewCtx<'_>) {
    ui.spacing_mut().item_spacing.y = 6.0;
    for block in blocks {
        block_ui(ui, block, cx, 0);
    }
    ui.add_space(40.0);
}

fn block_ui(ui: &mut egui::Ui, block: &Block, cx: &mut PreviewCtx<'_>, indent: usize) {
    match block {
        Block::Heading { level, inlines } => {
            let size = cx.theme.heading_px(*level);
            if *level >= 3 {
                ui.add_space(8.0);
            } else {
                ui.add_space(14.0);
            }
            let width = cx.width.max(80.0);
            let job = build_job(
                inlines,
                cx,
                size,
                egui::Color32::from_rgb(
                    cx.theme.heading.0,
                    cx.theme.heading.1,
                    cx.theme.heading.2,
                ),
                true,
                width,
                &mut Vec::new(),
            );
            ui.add(egui::Label::new(job).selectable(true));
            if *level <= 2 {
                let rect = ui.available_rect_before_wrap();
                ui.painter().hline(
                    rect.x_range(),
                    rect.top(),
                    egui::Stroke::new(1.0, cx.color(cx.theme.rule)),
                );
                ui.add_space(2.0);
            }
        }
        Block::Paragraph { inlines } => paragraph_ui(ui, inlines, cx, None),
        Block::Code { lang, code } => {
            let lang_id = code_lang(lang);
            if let Some(kind) = lang_id.as_deref().and_then(DiagramKind::from_lang) {
                diagram_ui(ui, kind, code, cx);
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
        // 原始 HTML 块：不解释为标记，按代码块展示（旧版是交给浏览器渲染的）
        Block::RawHtml { html } => {
            let mut text = String::new();
            text.push_str("HTML\n");
            text.push_str(html.trim_end());
            code_block_ui(ui, html, Some("html"), cx);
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

fn table_ui(
    ui: &mut egui::Ui,
    aligns: &[Align],
    header: &[md_core::Cell],
    rows: &[Vec<md_core::Cell>],
    cx: &mut PreviewCtx<'_>,
) {
    let border = cx.color(cx.theme.table_border);
    let header_bg = cx.color(cx.theme.table_header_bg);
    let stroke = egui::Stroke::new(1.0, border);
    let cell_width = {
        let columns = header.len().max(rows.first().map_or(0, Vec::len)).max(1);
        ((cx.width - 4.0) / columns as f32 - 18.0).max(60.0)
    };
    ui.add_space(4.0);
    egui::Grid::new(egui::Id::unique(("table", header.len(), rows.len())))
        .spacing(egui::vec2(0.0, 0.0))
        .show(ui, |ui| {
            if !header.is_empty() {
                for (column, cell) in header.iter().enumerate() {
                    table_cell_ui(
                        ui,
                        cell,
                        aligns.get(column),
                        header_bg,
                        stroke,
                        cell_width,
                        cx,
                        true,
                    );
                }
                ui.end_row();
            }
            for row in rows {
                for (column, cell) in row.iter().enumerate() {
                    table_cell_ui(
                        ui,
                        cell,
                        aligns.get(column),
                        egui::Color32::TRANSPARENT,
                        stroke,
                        cell_width,
                        cx,
                        false,
                    );
                }
                ui.end_row();
            }
        });
    ui.add_space(4.0);
}

#[allow(clippy::too_many_arguments)]
fn table_cell_ui(
    ui: &mut egui::Ui,
    cell: &[Inline],
    align: Option<&Align>,
    fill: egui::Color32,
    stroke: egui::Stroke,
    width: f32,
    cx: &mut PreviewCtx<'_>,
    is_header: bool,
) {
    let layout = match align.copied().unwrap_or(Align::None) {
        Align::Center => egui::Layout::top_down(egui::Align::Center),
        Align::Right => egui::Layout::top_down(egui::Align::Max),
        _ => egui::Layout::top_down(egui::Align::Min),
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .inner_margin(egui::Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width(width);
            ui.with_layout(layout, |ui| {
                let color = if is_header {
                    cx.color(cx.theme.heading)
                } else {
                    cx.color(cx.theme.text)
                };
                paragraph_with(ui, cell, cx, color, is_header, None);
            });
        });
}

fn math_block_ui(ui: &mut egui::Ui, tex: &str, display: bool, cx: &mut PreviewCtx<'_>) {
    let ppp = ui.ctx().pixels_per_point();
    match cx
        .cache
        .math(ui.ctx(), tex, display, cx.theme.math_px * ppp, cx.theme.text.tuple())
    {
        Ok(loaded) => {
            let available = cx.width;
            let mut size = loaded.size;
            if size.x > available && size.x > 0.0 {
                size *= available / size.x;
            }
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(available, size.y + 6.0),
                egui::Sense::hover(),
            );
            let x = rect.left() + ((available - size.x) * 0.5).max(0.0);
            let image_rect = egui::Rect::from_min_size(
                egui::pos2(x, rect.top() + 3.0),
                size,
            );
            ui.painter().image(
                loaded.texture.id(),
                image_rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        Err(err) => error_block(ui, &err, tex, cx),
    }
}

fn diagram_ui(ui: &mut egui::Ui, kind: DiagramKind, source: &str, cx: &mut PreviewCtx<'_>) {
    let ppp = ui.ctx().pixels_per_point();
    match cx.cache.diagram(ui.ctx(), kind, source, ppp) {
        Ok(loaded) => {
            let available = cx.width;
            let mut size = loaded.size;
            if size.x > available && size.x > 0.0 {
                size *= available / size.x;
            }
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(available, size.y + 8.0), egui::Sense::hover());
            let x = rect.left() + ((available - size.x) * 0.5).max(0.0);
            let image_rect = egui::Rect::from_min_size(egui::pos2(x, rect.top() + 4.0), size);
            ui.painter().image(
                loaded.texture.id(),
                image_rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        Err(err) => error_block(ui, &err, source, cx),
    }
}

fn code_block_ui(ui: &mut egui::Ui, code: &str, lang: Option<&str>, cx: &mut PreviewCtx<'_>) {
    let size = cx.theme.code_px;
    let lines = highlight::highlight(code, lang);
    let mut job = egui::text::LayoutJob::default();
    // 按预览宽度折行：预览区通常较窄，硬折行比横向滚动更实用，也避免被裁掉
    job.wrap = egui::text::TextWrapping {
        max_width: (cx.width - 32.0).max(80.0),
        break_anywhere: true,
        ..Default::default()
    };
    for line in &lines {
        for span in line {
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
    let path = resolve_path(cx.base_dir.as_deref(), url);
    match cx.cache.image_file(ui.ctx(), &path) {
        Ok(loaded) => {
            let available = cx.width;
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
        Err(err) => error_block(ui, &err, url, cx),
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

/// 错误块：公式/图表的解析失败在这里显性化（不崩、不静默）。
fn error_block(ui: &mut egui::Ui, err: &str, source: &str, cx: &mut PreviewCtx<'_>) {
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(0xfd, 0xf0, 0xef))
        .stroke(egui::Stroke::new(1.0, cx.color(cx.theme.error)))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .corner_radius(egui::CornerRadius::same(4))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(err)
                    .color(cx.color(cx.theme.error))
                    .size(cx.theme.body_px * 0.9),
            );
            ui.label(
                egui::RichText::new(source.trim())
                    .monospace()
                    .size(cx.theme.code_px * 0.9)
                    .color(cx.color(cx.theme.muted)),
            );
        });
    ui.add_space(2.0);
}

fn paragraph_ui(
    ui: &mut egui::Ui,
    inlines: &[Inline],
    cx: &mut PreviewCtx<'_>,
    color: Option<egui::Color32>,
) {
    let color = color.unwrap_or_else(|| cx.color(cx.theme.text));
    paragraph_with(ui, inlines, cx, color, false, None);
}

fn paragraph_with(
    ui: &mut egui::Ui,
    inlines: &[Inline],
    cx: &mut PreviewCtx<'_>,
    color: egui::Color32,
    strong: bool,
    max_width: Option<f32>,
) {
    let size = cx.body_size();
    let has_atom = inlines
        .iter()
        .any(|inline| matches!(inline, Inline::Math { .. } | Inline::Image { .. }));
    let wrap_width = max_width.unwrap_or(cx.width);

    if !has_atom {
        let mut links = Vec::new();
        let job = build_job(inlines, cx, size, color, strong, wrap_width, &mut links);
        let response = ui.add(egui::Label::new(job.clone()).selectable(true));
        handle_links(ui, &response, job, links);
        return;
    }

    // 含行内公式/图片：按"文本段 + 原子"分段，文本段自然尺寸并排，原子就地画位图
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let mut run: Vec<Inline> = Vec::new();
        for inline in inlines {
            match inline {
                Inline::Math { tex, display } => {
                    if !run.is_empty() {
                        let mut links = Vec::new();
                        let job = build_job(
                            &run,
                            cx,
                            size,
                            color,
                            strong,
                            f32::INFINITY,
                            &mut links,
                        );
                        let response = ui.add(egui::Label::new(job.clone()).selectable(true));
                        handle_links(ui, &response, job, links);
                        run.clear();
                    }
                    inline_math_ui(ui, tex, *display, cx);
                }
                Inline::Image { url, alt, .. } => {
                    if !run.is_empty() {
                        let mut links = Vec::new();
                        let job = build_job(
                            &run,
                            cx,
                            size,
                            color,
                            strong,
                            f32::INFINITY,
                            &mut links,
                        );
                        ui.add(egui::Label::new(job.clone()).selectable(true));
                        run.clear();
                    }
                    ui.label(
                        egui::RichText::new(format!("🖼 {alt}"))
                            .size(size * 0.9)
                            .color(cx.color(cx.theme.muted)),
                    );
                    let _ = url;
                }
                other => run.push(other.clone()),
            }
        }
        if !run.is_empty() {
            let mut links = Vec::new();
            let job = build_job(&run, cx, size, color, strong, f32::INFINITY, &mut links);
            ui.add(egui::Label::new(job.clone()).selectable(true));
        }
    });
}

fn inline_math_ui(ui: &mut egui::Ui, tex: &str, display: bool, cx: &mut PreviewCtx<'_>) {
    let ppp = ui.ctx().pixels_per_point();
    match cx
        .cache
        .math(ui.ctx(), tex, display, cx.theme.math_px * ppp, cx.theme.text.tuple())
    {
        Ok(loaded) => {
            let (rect, _) = ui.allocate_exact_size(loaded.size, egui::Sense::hover());
            ui.painter().image(
                loaded.texture.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
        Err(err) => {
            ui.label(
                egui::RichText::new(format!("〔{err}〕"))
                    .size(cx.theme.body_px * 0.85)
                    .color(cx.color(cx.theme.error)),
            );
        }
    }
}

/// 一次链接点击命中区域（byte range + URL）。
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
        font_id: egui::FontId::new(size, egui::FontFamily::Proportional),
        color,
        italics: false,
        ..Default::default()
    };
    let strong_format = egui::TextFormat {
        font_id: egui::FontId::new(size, bold_family.clone()),
        color,
        ..Default::default()
    };
    push_inlines(&mut job, inlines, cx, size, color, strong, &base, &strong_format, links);
    job
}

#[allow(clippy::too_many_arguments)]
fn push_inlines(
    job: &mut egui::text::LayoutJob,
    inlines: &[Inline],
    cx: &PreviewCtx<'_>,
    size: f32,
    color: egui::Color32,
    strong: bool,
    base: &egui::TextFormat,
    strong_format: &egui::TextFormat,
    links: &mut Vec<LinkHit>,
) {
    let bold_family = egui::FontFamily::Name("bold".into());
    for inline in inlines {
        match inline {
            Inline::Text(text) => {
                let format = if strong { strong_format.clone() } else { base.clone() };
                job.append(text, 0.0, format);
            }
            Inline::SoftBreak => job.append(" ", 0.0, base.clone()),
            Inline::HardBreak => job.append("\n", 0.0, base.clone()),
            Inline::Code(code) => {
                job.append(
                    code,
                    0.0,
                    egui::TextFormat {
                        font_id: egui::FontId::monospace(size * 0.92),
                        color: cx.color(cx.theme.code_text),
                        background: cx.color(cx.theme.inline_code_bg),
                        expand_bg: 1.5,
                        ..Default::default()
                    },
                );
            }
            Inline::Emph(children) => {
                let italic = egui::TextFormat {
                    italics: true,
                    ..if strong { strong_format.clone() } else { base.clone() }
                };
                push_inlines(
                    job,
                    children,
                    cx,
                    size,
                    color,
                    strong,
                    &italic,
                    strong_format,
                    links,
                );
            }
            Inline::Strong(children) => {
                let strong_fmt = egui::TextFormat {
                    font_id: egui::FontId::new(size, bold_family.clone()),
                    color,
                    ..Default::default()
                };
                push_inlines(
                    job,
                    children,
                    cx,
                    size,
                    color,
                    true,
                    &strong_fmt,
                    &strong_fmt,
                    links,
                );
            }
            Inline::Strike(children) => {
                let strike = egui::TextFormat {
                    strikethrough: egui::Stroke::new(1.0, color),
                    ..base.clone()
                };
                push_inlines(
                    job,
                    children,
                    cx,
                    size,
                    color,
                    strong,
                    &strike,
                    strong_format,
                    links,
                );
            }
            Inline::Link { url, children } => {
                let start_byte = job.text.len();
                let link_format = egui::TextFormat {
                    color: cx.color(cx.theme.link),
                    underline: egui::Stroke::new(1.0, cx.color(cx.theme.link)),
                    ..base.clone()
                };
                push_inlines(
                    job,
                    children,
                    cx,
                    size,
                    color,
                    strong,
                    &link_format,
                    strong_format,
                    links,
                );
                links.push(LinkHit {
                    url: url.clone(),
                    start_byte,
                    end_byte: job.text.len(),
                });
            }
            Inline::Image { alt, .. } => {
                job.append(
                    &format!("🖼 {alt}"),
                    0.0,
                    egui::TextFormat {
                        color: cx.color(cx.theme.muted),
                        ..base.clone()
                    },
                );
            }
            Inline::Math { tex, .. } => {
                job.append(
                    &format!(" ${tex}$ "),
                    0.0,
                    egui::TextFormat {
                        color: cx.color(cx.theme.code_text),
                        ..base.clone()
                    },
                );
            }
        }
    }
}

/// 让预览里的链接可以点开（命中检测基于 galley 的字符位置）。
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
