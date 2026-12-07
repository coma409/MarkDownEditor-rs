//! 应用主体：菜单、标签栏、左右分栏、查找替换、文件 IO。

use std::path::{Path, PathBuf};

use eframe::egui;
use md_core::{Block, Document, Theme, search};

use crate::assets::AssetCache;
use crate::dialogs::{self, FindState};
use crate::editor;
use crate::preview::{self, PreviewCtx};

/// 一个标签页。
pub struct Tab {
    pub id: u64,
    pub doc: Document,
    pub blocks: Vec<Block>,
    /// 正文变了但还没重新解析（自动渲染关闭、或防抖等待中）
    pub needs_parse: bool,
    /// 内容版本号：一旦重新解析就自增，预览据此判断高度缓存是否失效
    pub revision: u64,
    /// 预览高度缓存（虚拟化用）
    pub layout: preview::LayoutCache,
    /// 输入防抖：到这个时刻才重新解析（大文件时不至于每敲一个字就重排整篇）
    pub parse_due: Option<std::time::Instant>,
    pub editing_title: bool,
    pub title_buffer: String,
    /// 待应用的光标/选区（字符下标）
    pub pending_selection: Option<(usize, usize)>,
    pub scroll_editor: f32,
    pub scroll_preview: f32,
}

impl Tab {
    fn new(id: u64, doc: Document, parse_now: bool) -> Self {
        let blocks = if parse_now {
            md_core::parse(&doc.text)
        } else {
            Vec::new()
        };
        let title_buffer = doc.title.clone();
        Self {
            id,
            doc,
            blocks,
            needs_parse: false,
            revision: 1,
            layout: preview::LayoutCache::default(),
            parse_due: None,
            editing_title: false,
            title_buffer,
            pending_selection: None,
            scroll_editor: 0.0,
            scroll_preview: 0.0,
        }
    }
}

/// 由界面产生的操作（先收集、后执行，避免借用冲突）。
enum Action {
    NewTab,
    Open,
    Save,
    SaveAs,
    SaveAll,
    ExportHtml,
    Quit,
    CloseTab(usize),
    SelectTab(usize),
    ToggleAutoRender,
    RenderNow,
    ShowFind,
    ShowReplace,
}

/// 滚动同步状态（沿用旧版"按比例联动"的思路）。
#[derive(Default)]
struct ScrollSync {
    prev_editor: f32,
    prev_preview: f32,
    force_editor: Option<f32>,
    force_preview: Option<f32>,
}

impl ScrollSync {
    fn apply(&mut self, editor: (f32, f32), preview: (f32, f32)) {
        let editor_moved = (editor.0 - self.prev_editor).abs() > 0.5;
        let preview_moved = (preview.0 - self.prev_preview).abs() > 0.5;
        if editor.1 > 1.0 && preview.1 > 1.0 {
            if editor_moved && !preview_moved {
                let ratio = (editor.0 / editor.1).clamp(0.0, 1.0);
                self.force_preview = Some(ratio * preview.1);
            } else if preview_moved && !editor_moved {
                let ratio = (preview.0 / preview.1).clamp(0.0, 1.0);
                self.force_editor = Some(ratio * editor.1);
            }
        }
        self.prev_editor = editor.0;
        self.prev_preview = preview.0;
    }
}

pub struct MdApp {
    tabs: Vec<Tab>,
    active: usize,
    next_tab_id: u64,
    untitled_seq: u32,
    autorender: bool,
    theme: Theme,
    cache: AssetCache,
    find: FindState,
    show_find: bool,
    show_replace: bool,
    sync: ScrollSync,
    status: String,
    font_note: String,
    /// 自检截图：`--screenshot <路径>` 时，稳定 8 帧后截屏存盘并退出
    shot: Option<ShotRequest>,
    /// 帧耗时自检：`--profile <帧数> [--profile-log <csv>]`
    profile: Option<Profile>,
    /// 上一帧里编辑区 / 预览区各自的耗时（毫秒），自检用
    last_editor_ms: f32,
    last_preview_ms: f32,
    /// 自检截图时先用这个偏移滚动预览（`--scroll <像素>`），验证深处渲染
    shot_scroll: Option<f32>,
}

/// 帧耗时自检状态。
struct Profile {
    frames: u32,
    log: PathBuf,
    samples: Vec<f32>,
    panes: Vec<f32>,
    editor: Vec<f32>,
    preview: Vec<f32>,
}

/// 自检截图请求（自动化验收用：不依赖窗口层级，程序自己截自己的画面）。
struct ShotRequest {
    path: std::path::PathBuf,
    frame: u32,
    sent: bool,
}

impl MdApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let font_note = match crate::fonts::install(&cc.egui_ctx) {
            Some(path) => format!("中文字体：{path}"),
            None => "警告：未找到系统中文字体，中文可能显示为方块".to_string(),
        };
        cc.egui_ctx.set_theme(egui::ThemePreference::Light);
        cc.egui_ctx.all_styles_mut(|style| {
            style.visuals = egui::Visuals::light();
            style.spacing.item_spacing = egui::vec2(6.0, 4.0);
        });

        // 命令行给了文件就直接打开，否则开一个空白标签
        let argv: Vec<String> = std::env::args().skip(1).collect();
        let mut shot = None;
        let mut profile = None;
        let mut scroll_to: Option<f32> = None;
        let mut cli_files: Vec<PathBuf> = Vec::new();
        let mut index = 0;
        while index < argv.len() {
            if argv[index] == "--scroll" {
                scroll_to = argv.get(index + 1).and_then(|value| value.parse::<f32>().ok());
                index += 2;
                continue;
            }
            if argv[index] == "--profile" {
                let frames = argv
                    .get(index + 1)
                    .and_then(|value| value.parse::<u32>().ok())
                    .unwrap_or(30);
                let log = argv
                    .get(index + 2)
                    .filter(|value| !value.starts_with("--"))
                    .map(PathBuf::from)
                    .unwrap_or_else(|| std::env::temp_dir().join("md-app-profile.csv"));
                let consumed = if argv.get(index + 2).is_some_and(|v| !v.starts_with("--")) {
                    3
                } else {
                    2
                };
                profile = Some(Profile {
                    frames,
                    log,
                    samples: Vec::new(),
                    panes: Vec::new(),
                    editor: Vec::new(),
                    preview: Vec::new(),
                });
                index += consumed;
                continue;
            }
            if argv[index] == "--screenshot" {
                if let Some(path) = argv.get(index + 1) {
                    shot = Some(ShotRequest {
                        path: PathBuf::from(path),
                        frame: 0,
                        sent: false,
                    });
                }
                index += 2;
                continue;
            }
            let path = PathBuf::from(&argv[index]);
            if path.is_file() {
                cli_files.push(path);
            }
            index += 1;
        }

        let mut app = Self {
            tabs: Vec::new(),
            active: 0,
            next_tab_id: 1,
            untitled_seq: 1,
            autorender: true,
            theme: Theme::default(),
            cache: AssetCache::default(),
            find: FindState::default(),
            show_find: false,
            show_replace: false,
            sync: ScrollSync::default(),
            status: font_note.clone(),
            font_note,
            shot,
            profile,
            last_editor_ms: 0.0,
            last_preview_ms: 0.0,
            shot_scroll: scroll_to,
        };

        if cli_files.is_empty() {
            app.push_tab(Document::new("Tab1"));
        } else {
            for path in cli_files {
                app.open_path(&path);
            }
        }
        app
    }

    fn push_tab(&mut self, doc: Document) -> usize {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let tab = Tab::new(id, doc, self.autorender);
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.sync = ScrollSync::default();
        self.active
    }

    fn new_untitled(&mut self) {
        self.untitled_seq += 1;
        let doc = Document::new(format!("Untitled{}", self.untitled_seq));
        self.push_tab(doc);
    }

    fn open_path(&mut self, path: &Path) {
        match Document::open(path) {
            Ok(doc) => {
                let title = doc.title.clone();
                self.push_tab(doc);
                self.status = format!("已打开 {}", path.display());
                let _ = title;
            }
            Err(err) => self.status = err,
        }
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.active = 0;
        } else if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        } else if index < self.active {
            self.active -= 1;
        }
        self.sync = ScrollSync::default();
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        use egui::{Key, Modifiers};
        let mut push = |modifiers: Modifiers, key: Key, action: Action| {
            if ctx.input_mut(|input| input.consume_shortcut(&egui::KeyboardShortcut::new(modifiers, key))) {
                actions.push(action);
            }
        };
        push(Modifiers::COMMAND, Key::N, Action::NewTab);
        push(Modifiers::COMMAND, Key::O, Action::Open);
        push(Modifiers::COMMAND, Key::S, Action::Save);
        push(
            Modifiers::COMMAND | Modifiers::SHIFT,
            Key::S,
            Action::SaveAs,
        );
        push(Modifiers::COMMAND, Key::F, Action::ShowFind);
        push(Modifiers::COMMAND, Key::H, Action::ShowReplace);
        push(Modifiers::COMMAND, Key::R, Action::RenderNow);
        push(Modifiers::COMMAND, Key::W, Action::CloseTab(self.active));
        push(Modifiers::ALT, Key::Enter, Action::ToggleAutoRender);
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        egui::Panel::top("menu-bar").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("文件", |ui| {
                    if ui.button("新建标签        Ctrl+N").clicked() {
                        actions.push(Action::NewTab);
                        ui.close();
                    }
                    if ui.button("打开…           Ctrl+O").clicked() {
                        actions.push(Action::Open);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("保存            Ctrl+S").clicked() {
                        actions.push(Action::Save);
                        ui.close();
                    }
                    if ui.button("另存为…         Ctrl+Shift+S").clicked() {
                        actions.push(Action::SaveAs);
                        ui.close();
                    }
                    if ui.button("全部保存").clicked() {
                        actions.push(Action::SaveAll);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("导出 HTML…").clicked() {
                        actions.push(Action::ExportHtml);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("退出").clicked() {
                        actions.push(Action::Quit);
                        ui.close();
                    }
                });
                ui.menu_button("编辑", |ui| {
                    let mut autorender = self.autorender;
                    if ui.checkbox(&mut autorender, "自动渲染  Alt+Enter").changed() {
                        actions.push(Action::ToggleAutoRender);
                    }
                    if ui.button("立即渲染        Ctrl+R").clicked() {
                        actions.push(Action::RenderNow);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("查找…           Ctrl+F").clicked() {
                        actions.push(Action::ShowFind);
                        ui.close();
                    }
                    if ui.button("替换…           Ctrl+H").clicked() {
                        actions.push(Action::ShowReplace);
                        ui.close();
                    }
                });
                ui.menu_button("标签", |ui| {
                    if ui.button("关闭当前标签    Ctrl+W").clicked() {
                        actions.push(Action::CloseTab(self.active));
                        ui.close();
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let hint = if self.autorender {
                        "自动渲染：开"
                    } else {
                        "自动渲染：关"
                    };
                    ui.label(egui::RichText::new(hint).small());
                });
            });
        });
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        egui::Panel::top("tab-bar").show(ui, |ui| {
            egui::ScrollArea::horizontal()
                .id_salt("tab-scroll")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let mut select: Option<usize> = None;
                        let mut close: Option<usize> = None;
                        for (index, tab) in self.tabs.iter_mut().enumerate() {
                            let selected = index == self.active;
                            egui::Frame::new()
                                .fill(if selected {
                                    egui::Color32::from_rgb(0xe8, 0xf1, 0xfb)
                                } else {
                                    egui::Color32::TRANSPARENT
                                })
                                .inner_margin(egui::Margin::symmetric(8, 3))
                                .corner_radius(egui::CornerRadius::same(4))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        if tab.editing_title {
                                            let response = ui.add(
                                                egui::TextEdit::singleline(&mut tab.title_buffer)
                                                    .desired_width(120.0),
                                            );
                                            response.request_focus();
                                            if response.lost_focus()
                                                || ui.input(|i| i.key_pressed(egui::Key::Enter))
                                            {
                                                if !tab.title_buffer.trim().is_empty() {
                                                    tab.doc.title = tab.title_buffer.trim().to_string();
                                                }
                                                tab.editing_title = false;
                                            }
                                        } else {
                                            let label = egui::RichText::new(tab.doc.display_title());
                                            let response = ui.selectable_label(selected, label);
                                            if response.clicked() {
                                                select = Some(index);
                                            }
                                            if response.double_clicked() {
                                                tab.editing_title = true;
                                                tab.title_buffer = tab.doc.title.clone();
                                            }
                                        }
                                        if ui
                                            .small_button("×")
                                            .on_hover_text("关闭标签")
                                            .clicked()
                                        {
                                            close = Some(index);
                                        }
                                    });
                                });
                        }
                        if ui.button("＋").on_hover_text("新建标签").clicked() {
                            actions.push(Action::NewTab);
                        }
                        if let Some(index) = select {
                            actions.push(Action::SelectTab(index));
                        }
                        if let Some(index) = close {
                            actions.push(Action::CloseTab(index));
                        }
                    });
                });
        });
    }

    fn panes(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if self.tabs.is_empty() {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.centered_and_justified(|ui| {
                    ui.label("没有打开的文档，按 Ctrl+N 新建或 Ctrl+O 打开。");
                });
            });
            return;
        }
        let index = self.active.min(self.tabs.len() - 1);
        // 应用查找定位
        if let Some((start, end)) = self.tabs[index].pending_selection.take() {
            editor::set_selection(
                &ctx,
                egui::Id::unique(("editor", self.tabs[index].id)),
                start,
                end,
            );
        }

        let autorender = self.autorender;
        let force_editor = self.sync.force_editor.take();
        if let Some(offset) = self.shot_scroll.take() {
            self.tabs[index].scroll_preview = offset;
            self.sync.force_preview = Some(offset);
        }
        let mut editor_metrics = (0.0f32, 0.0f32);
        let mut edited = false;
        let split_width = (ui.available_width() * 0.5 - 12.0).max(240.0);
        let editor_start = std::time::Instant::now();
        {
            let tab = &mut self.tabs[index];
            egui::Panel::left("editor-panel")
                .resizable(true)
                .min_size(240.0)
                .default_size(split_width)
                .show(ui, |ui| {
                    ui.painter().rect_filled(
                        ui.available_rect_before_wrap(),
                        0.0,
                        egui::Color32::from_rgb(0xfa, 0xfa, 0xfa),
                    );
                    let out = editor::show(
                        ui,
                        &mut tab.doc.text,
                        egui::Id::unique(("editor", tab.id)),
                        force_editor,
                    );
                    edited = out.changed;
                    tab.scroll_editor = out.offset;
                    editor_metrics = (out.offset, out.max_offset);
                });
            if edited {
                tab.doc.dirty = true;
                if autorender {
                    // 防抖：停手 350 ms 再重排，避免大文件下每敲一个字都全量渲染
                    tab.needs_parse = true;
                    tab.parse_due = Some(
                        std::time::Instant::now() + std::time::Duration::from_millis(350),
                    );
                }
            }
            let due = tab.parse_due;
            let ready = match due {
                Some(at) => std::time::Instant::now() >= at,
                None => tab.needs_parse,
            };
            if tab.needs_parse && ready {
                tab.blocks = md_core::parse(&tab.doc.text);
                tab.needs_parse = false;
                tab.revision = tab.revision.wrapping_add(1);
                tab.layout.invalidate();
                tab.parse_due = None;
                tab.revision = tab.revision.wrapping_add(1);
                tab.layout.invalidate();
            } else if let Some(at) = due {
                let wait = at.saturating_duration_since(std::time::Instant::now());
                ctx.request_repaint_after(wait);
            }
        }

        self.last_editor_ms = editor_start.elapsed().as_secs_f32() * 1000.0;
        let preview_start = std::time::Instant::now();
        let force_preview = self.sync.force_preview.take();
        let mut preview_metrics = (0.0f32, 0.0f32);
        {
            let theme = self.theme.clone();
            let cache = &mut self.cache;
            let tab = &mut self.tabs[index];
            let base_dir = tab
                .doc
                .path
                .as_ref()
                .and_then(|path| path.parent().map(Path::to_path_buf));
            egui::CentralPanel::default().show(ui, |ui| {
                // 明确给定内容宽度，避免 ScrollArea 内部 available_width 带来的歧义
                let content_width = (ui.available_width() - 22.0).max(160.0);
                let mut area = egui::ScrollArea::vertical()
                    .id_salt(("preview", tab.id))
                    .auto_shrink([false, false]);
                if let Some(offset) = force_preview {
                    area = area.vertical_scroll_offset(offset);
                }
                let mut anchor_delta = 0.0;
                let output = area.show(ui, |ui| {
                    let mut cx = PreviewCtx {
                        theme: &theme,
                        cache,
                        base_dir,
                        width: content_width,
                        measuring: false,
                    };
                    anchor_delta =
                        preview::show(ui, &tab.blocks, &mut cx, &mut tab.layout, tab.revision);
                });
                let offset = output.state.clamped_offset().y;
                // 测量让视口上方变高/变矮时，补偿滚动量（画面不跳）
                if anchor_delta.abs() > 0.5 {
                    self.sync.force_preview = Some((offset + anchor_delta).max(0.0));
                }
                tab.scroll_preview = offset;
                preview_metrics = (
                    offset,
                    (output.content_size.y - output.inner_rect.height()).max(0.0),
                );
            });
        }
        self.last_preview_ms = preview_start.elapsed().as_secs_f32() * 1000.0;
        self.sync.apply(editor_metrics, preview_metrics);
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status-bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(&self.status).small());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(tab) = self.active_tab() {
                        let path = tab
                            .doc
                            .path
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_else(|| "未保存".to_string());
                        let info = format!(
                            "{}｜{} 字｜{} 块",
                            path,
                            tab.doc.text.chars().count(),
                            tab.blocks.len()
                        );
                        ui.label(egui::RichText::new(info).small());
                    }
                    ui.label(egui::RichText::new(&self.font_note).small().weak());
                });
            });
        });
    }

    fn find_panel(&mut self, ctx: &egui::Context) {
        if !self.show_find && !self.show_replace {
            return;
        }
        let Some(tab) = self.active_tab() else {
            return;
        };
        if self.find.stale {
            let text = tab.doc.text.clone();
            self.find.refresh(&text);
        }
        let output = dialogs::show(ctx, &mut self.find, &mut self.show_find, &mut self.show_replace);
        let mut current_range = None;
        if output.next {
            let total = self.find.matches.len();
            if total > 0 {
                self.find.index = (self.find.index + 1) % total;
            }
            current_range = Some(());
        }
        if output.prev {
            let total = self.find.matches.len();
            if total > 0 {
                self.find.index = (self.find.index + total - 1) % total;
            }
            current_range = Some(());
        }
        if let Some(index) = output.go_to {
            self.find.index = index;
            current_range = Some(());
        }
        let text = self.tabs[self.active].doc.text.clone();
        if current_range.is_some() {
            if let Some((start, end)) = self.find.current_char_range(&text) {
                self.tabs[self.active].pending_selection = Some((start, end));
            }
        }
        if output.replace_one {
            if let Some((start, end)) = self.find.current_char_range(&text) {
                let mut new_text = String::with_capacity(text.len());
                new_text.push_str(&text[..search::char_to_byte(&text, start)]);
                new_text.push_str(&self.find.replacement);
                new_text.push_str(&text[search::char_to_byte(&text, end)..]);
                let tab = &mut self.tabs[self.active];
                tab.doc.text = new_text;
                tab.doc.dirty = true;
                tab.needs_parse = true;
                let text = tab.doc.text.clone();
                self.find.refresh(&text);
                self.status = "已替换 1 处".to_string();
            }
        }
        if output.replace_all {
            match search::replace_all(
                &text,
                &self.find.query,
                self.find.use_regex,
                &self.find.replacement,
            ) {
                Ok(new_text) => {
                    let count = self.find.matches.len();
                    let tab = &mut self.tabs[self.active];
                    tab.doc.text = new_text;
                    tab.doc.dirty = true;
                    tab.needs_parse = true;
                    let text = tab.doc.text.clone();
                    self.find.refresh(&text);
                    self.status = format!("已替换 {count} 处");
                }
                Err(err) => self.status = err,
            }
        }
    }

    fn apply_actions(&mut self, ctx: &egui::Context, actions: Vec<Action>) {
        for action in actions {
            match action {
                Action::NewTab => self.new_untitled(),
                Action::Open => {
                    let picked = rfd::FileDialog::new()
                        .add_filter("Markdown", &["md", "markdown"])
                        .add_filter("文本", &["txt"])
                        .add_filter("全部文件", &["*"])
                        .pick_files();
                    if let Some(paths) = picked {
                        for path in paths {
                            self.open_path(&path);
                        }
                    }
                }
                Action::Save => self.save_active(false),
                Action::SaveAs => self.save_active(true),
                Action::SaveAll => self.save_all(),
                Action::ExportHtml => self.export_html(),
                Action::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Action::CloseTab(index) => self.close_tab(index),
                Action::SelectTab(index) => {
                    if index != self.active {
                        self.active = index;
                        self.sync = ScrollSync::default();
                    }
                }
                Action::ToggleAutoRender => {
                    self.autorender = !self.autorender;
                    if self.autorender {
                        for tab in &mut self.tabs {
                            tab.needs_parse = true;
                        }
                    }
                    self.status = format!(
                        "自动渲染已{}",
                        if self.autorender { "开启" } else { "关闭" }
                    );
                }
                Action::RenderNow => {
                    for tab in &mut self.tabs {
                        tab.blocks = md_core::parse(&tab.doc.text);
                        tab.needs_parse = false;
                    }
                    self.status = "已重新渲染".to_string();
                }
                Action::ShowFind => {
                    self.show_find = true;
                    self.show_replace = false;
                    self.find.stale = true;
                }
                Action::ShowReplace => {
                    self.show_replace = true;
                    self.show_find = true;
                    self.find.stale = true;
                }
            }
        }
    }

    fn save_active(&mut self, force_dialog: bool) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let has_path = tab.doc.path.is_some();
        if has_path && !force_dialog {
            match tab.doc.save() {
                Ok(()) => self.status = format!("已保存 {}", tab.doc.file_name()),
                Err(err) => self.status = err,
            }
            return;
        }
        let default_name = tab
            .doc
            .path
            .as_ref()
            .map(|path| path.file_name().map(|n| n.to_string_lossy().to_string()))
            .flatten()
            .unwrap_or_else(|| format!("{}.md", tab.doc.title));
        let picked = rfd::FileDialog::new()
            .add_filter("Markdown", &["md", "markdown"])
            .add_filter("HTML", &["html", "htm"])
            .set_file_name(&default_name)
            .save_file();
        let Some(path) = picked else {
            return;
        };
        let is_html = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"));
        if is_html {
            self.write_html_to(&path);
        } else {
            match tab.doc.save_as(&path) {
                Ok(()) => self.status = format!("已保存 {}", path.display()),
                Err(err) => self.status = err,
            }
        }
    }

    fn save_all(&mut self) {
        let mut saved = 0usize;
        let mut errors = Vec::new();
        for tab in &mut self.tabs {
            if tab.doc.path.is_some() {
                match tab.doc.save() {
                    Ok(()) => saved += 1,
                    Err(err) => errors.push(err),
                }
            }
        }
        self.status = if errors.is_empty() {
            format!("已保存 {saved} 个文件")
        } else {
            errors.join("；")
        };
    }

    fn export_html(&mut self) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let default_name = format!("{}.html", tab.doc.title);
        let picked = rfd::FileDialog::new()
            .add_filter("HTML", &["html", "htm"])
            .set_file_name(&default_name)
            .save_file();
        if let Some(path) = picked {
            self.write_html_to(&path);
        }
    }

    fn write_html_to(&mut self, path: &Path) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        // 导出前保证解析结果与正文一致
        let blocks = md_core::parse(&tab.doc.text);
        let options = md_core::HtmlExportOptions {
            title: tab.doc.title.clone(),
            theme: self.theme.clone(),
            math_px: self.theme.math_px as f64,
        };
        let html = md_core::html::document(&blocks, &options);
        match std::fs::write(path, html.as_bytes()) {
            Ok(()) => self.status = format!("已导出 {}", path.display()),
            Err(err) => self.status = format!("导出失败 {}：{err}", path.display()),
        }
    }

    fn update_window_title(&self, ctx: &egui::Context) {
        let title = match self.active_tab() {
            Some(tab) => format!("{} — Rust Markdown 编辑器", tab.doc.display_title()),
            None => "Rust Markdown 编辑器".to_string(),
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
    }
}

impl eframe::App for MdApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let frame_start = std::time::Instant::now();
        let ctx = ui.ctx().clone();
        // 收取后台公式渲染结果；有新结果或有在途任务就再排一帧
        let finished = self.cache.poll(&ctx);
        if finished > 0 || self.cache.has_pending() {
            ctx.request_repaint();
        }
        let mut actions = Vec::new();
        self.handle_shortcuts(&ctx, &mut actions);
        self.menu_bar(ui, &mut actions);
        self.tab_bar(ui, &mut actions);
        self.status_bar(ui);
        let panes_start = std::time::Instant::now();
        self.panes(ui);
        let panes_ms = panes_start.elapsed().as_secs_f32() * 1000.0;
        self.find_panel(&ctx);
        self.apply_actions(&ctx, actions);
        self.update_window_title(&ctx);
        self.drive_screenshot(&ctx);
        self.record_frame(frame_start.elapsed().as_secs_f32() * 1000.0, panes_ms, &ctx);
    }
}

impl MdApp {
    /// 记录一帧耗时（自检用），凑满帧数后写 CSV 并关窗。
    fn record_frame(&mut self, total_ms: f32, panes_ms: f32, ctx: &egui::Context) {
        let Some(profile) = self.profile.as_mut() else {
            return;
        };
        profile.samples.push(total_ms);
        profile.panes.push(panes_ms);
        profile.editor.push(self.last_editor_ms);
        profile.preview.push(self.last_preview_ms);
        if profile.samples.len() as u32 >= profile.frames {
            let mut out = String::from("frame,total_ms,panes_ms,editor_ms,preview_ms\n");
            for index in 0..profile.samples.len() {
                out.push_str(&format!(
                    "{index},{:.3},{:.3},{:.3},{:.3}\n",
                    profile.samples[index],
                    profile.panes[index],
                    profile.editor[index],
                    profile.preview[index]
                ));
            }
            let mut sorted = profile.samples.clone();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let median = sorted[sorted.len() / 2];
            let p95 = sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)];
            out.push_str(&format!(
                "# median_ms={median:.3} p95_ms={p95:.3} frames={}\n",
                sorted.len()
            ));
            let _ = std::fs::write(&profile.log, out);
            let log = profile.log.clone();
            self.profile = None;
            self.status = format!("帧耗时已写入 {}", log.display());
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        ctx.request_repaint();
    }

    /// 自检截图：等界面稳定几帧 → 请求一张截图 → 回调里写 PNG 并关窗。
    ///
    /// 用 egui 自己的截图通道（`Context::request_screenshot`），不依赖窗口是否在最前，
    /// 因此可以放在自动化验收里跑。
    fn drive_screenshot(&mut self, ctx: &egui::Context) {
        let Some(shot) = self.shot.as_mut() else {
            return;
        };
        shot.frame += 1;
        // 等布局测量与后台公式渲染都落定，再截图（否则拍到的是占位块）
        let settling = shot.frame < 8 || self.cache.has_pending();
        if settling && shot.frame < 240 {
            ctx.request_repaint();
            return;
        }
        if shot.sent {
            ctx.request_repaint();
            return;
        }
        shot.sent = true;
        let path = shot.path.clone();
        let inner_ctx = ctx.clone();
        // 先借用 ctx 发起请求，回调里用克隆出来的 inner_ctx 关窗
        ctx.request_screenshot(move |image| {
            let width = image.width() as u32;
            let height = image.height() as u32;
            // ColorImage::as_raw / 逐像素取色（0.38 的 pixels 字段是私有的）
            let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
            for y in 0..height {
                for x in 0..width {
                    let pixel = image[(x as usize, y as usize)];
                    pixels.extend_from_slice(&[pixel.r(), pixel.g(), pixel.b(), pixel.a()]);
                }
            }
            if let Some(buffer) = image::RgbaImage::from_raw(width, height, pixels) {
                let _ = buffer.save(&path);
            }
            inner_ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        });
        ctx.request_repaint();
    }
}
