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
    /// 每个块的源码起始行（1-based，与 blocks 一一对应）——按行同步滚动用
    pub block_lines: Vec<usize>,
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
    /// 待滚动到的字符位置（查找结果跳转）
    pub pending_editor_scroll: Option<usize>,
    /// 跳转后是否把焦点交给编辑区
    pub pending_focus_editor: bool,
    pub scroll_editor: f32,
    pub scroll_max: f32,
    pub scroll_preview: f32,
    /// 文本版本：任何改动正文的路径（敲字、替换、全部替换、自检插入）都要 +1，
    /// 编辑区的 galley 缓存靠它判断能否复用
    pub text_version: u64,
    /// 高亮版本：查找命中集合或当前命中变化时 +1
    pub highlight_version: u64,
    /// 每个标签自己的排版缓存（切回来直接复用，不再整篇重排）
    pub editor_layout: crate::editor::LayoutCache,
}

impl Tab {
    fn new(id: u64, doc: Document, parse_now: bool) -> Self {
        let (blocks, block_lines) = if parse_now {
            md_core::parse_with_lines(&doc.text)
        } else {
            (Vec::new(), Vec::new())
        };
        let title_buffer = doc.title.clone();
        Self {
            id,
            doc,
            blocks,
            block_lines,
            needs_parse: false,
            revision: 1,
            layout: preview::LayoutCache::default(),
            parse_due: None,
            editing_title: false,
            title_buffer,
            pending_selection: None,
            pending_editor_scroll: None,
            pending_focus_editor: false,
            scroll_editor: 0.0,
            scroll_max: 0.0,
            scroll_preview: 0.0,
            text_version: 0,
            highlight_version: 0,
            editor_layout: crate::editor::LayoutCache::default(),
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
    /// 直接切到某个浏览模式
    SetView(crate::view::ViewMode),
    /// 循环切换浏览模式（Ctrl+P）
    CycleView,
    RenderNow,
    ShowFind,
    ShowReplace,
}

/// 滚动同步状态（沿用旧版"按比例联动"的思路）。
/// 源码 ↔ 预览的同步滚动。
///
/// 参考 VNote（`markdownviewwindow2.cpp` 的 `syncEditorPositionToPreview` +
/// `nodelinemapper.js` 的 `getViewYOfLine`）：**按源码行号定位，不按滚动比例**。
/// 编辑器报出"视口顶部行号"，预览二分找"起始行 <= 该行"的最后一个块并落位；
/// 反向则取预览顶部块的起始行，让编辑器滚到那一行。图片/代码块/表格高度不均匀时，
/// 按比例联动必然累积错位，按行锚定则每一屏都对得上。
///
/// 防回环不靠"静音若干帧"这种计时猜测，而是看**本帧谁被程序化强制了**：
/// 被强制的一侧一律不当作"用户滚动"，所以联动只会发生一次，不会来回推。
#[derive(Default)]
struct ScrollSync {
    /// 上一帧：编辑区顶部行号 / 预览顶部块对应的源码行（留作诊断）
    prev_editor_line: usize,
    prev_preview_line: usize,
    /// 上一帧：两侧的滚动像素（判断"用户是否真的滚了"）
    prev_editor_offset: f32,
    prev_preview_offset: f32,
    /// 目标：下一帧要让编辑区 / 预览滚到的源码行
    editor_to_line: Option<usize>,
    preview_to_line: Option<usize>,
    /// 目标：直接用像素落位（查找跳转、--scroll 自检用）
    editor_to_px: Option<f32>,
    preview_to_px: Option<f32>,
    /// 预览重排中（高度在变）时不做行号换算
    hold: u32,
}

impl ScrollSync {
    /// 切文档/新建标签时的初值：基准线定在第 1 行，避免首帧被误判成"用户滚动"。
    fn fresh() -> Self {
        Self {
            prev_editor_line: 1,
            prev_preview_line: 1,
            ..Self::default()
        }
    }

    fn editor_scrolled(&mut self, line: usize) {
        self.preview_to_line = Some(line);
        self.prev_editor_line = line;
    }

    fn preview_scrolled(&mut self, line: usize) {
        self.editor_to_line = Some(line);
        self.prev_preview_line = line;
    }

    fn tick(&mut self) {
        self.hold = self.hold.saturating_sub(1);
    }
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
    /// 至少要等这么多帧才允许截（默认 8；配合 `--resize-at` 等自检动作时可加大）
    min_frame: u32,
    /// 至少等这么久（真实时间）才允许截，用于"等待外部按键注入"这类场景
    min_wait: Option<std::time::Duration>,
    /// 请求发起的时刻（配合 `min_wait`）
    started: std::time::Instant,
}

pub struct MdApp {
    /// 首帧是否已给窗口类装好浅色背景刷
    win_bg_done: bool,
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
    /// 左右分栏宽度策略（默认 1:1，窗口缩放时按比例跟随）
    split: crate::split::SplitRatio,
    /// 浏览模式：分栏 / 仅源码 / 仅渲染（`Ctrl+P` 循环）
    view: crate::view::ViewMode,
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
    /// 自检/启动时待执行的查找跳转（命中下标）
    find_pending_jump: Option<usize>,
    /// 自检：再等这么多帧后模拟一次编辑（敲字）
    sim_edit_in: Option<u32>,
    /// 自检：下一帧让编辑区滚到指定像素
    sim_scroll_editor: Option<f32>,
    /// 自检：模拟"用户把编辑区滚到第 N 行"
    sim_user_editor: Option<usize>,
    /// 自检：在第 N 帧关闭查找面板（复现"关闭后编辑器回滚"）
    close_find_at: Option<u32>,
    /// 应用自己的帧计数器（自检用，与 --profile 的计数无关）
    frame_no: u32,
    /// 上一帧查找面板是否开着（开/关会改变两侧宽度 → 触发重排，不能算用户滚动）
    prev_find_open: bool,
    /// 本帧是否有真实用户输入（滚动/拖动/按键）——只有这类帧才允许触发滚动联动
    input_active: bool,
    /// 自检用：模拟用户滚动的下一帧，把"这算用户输入"传给 panes
    sim_input: bool,
    /// 上一帧分栏可用总宽度（自检输出用）
    last_total_width: f32,
    /// 上一帧编辑区面板宽度（判断宽度是否在变）
    last_editor_width: f32,
    /// 拖动/缩放中：编辑区与预览都冻结排版
    drag_freeze: bool,
    /// 最近一次宽度变化的时刻：据此做**按时间**的冻结窗口。
    /// 用手感不规则的拖动时，帧间隔忽长忽短，按"帧数"冻结会提前过期，
    /// 于是中途插进一次 480 ms 的整篇重排——画面就停住（旧版那里是黑影）。
    last_resize_at: Option<std::time::Instant>,
    /// 自检：到第 N 帧把窗口尺寸改成指定大小（验证"缩放窗口时分栏按比例跟随"）
    resize_at: Option<(u32, [f32; 2])>,
    /// 自检：到第 N 帧把面板宽度改成指定值（模拟用户拖过分隔条）
    sim_split_at: Option<(u32, f32)>,
    /// 自检：模拟"用户把预览滚到第 N 行"
    sim_user_preview: Option<usize>,
    /// 自检：(是否编辑区, 目标行号)——下一帧直接落位，但不当成程序化滚动
    sim_scroll_to: Option<(bool, usize)>,
    /// 上一帧预览视口顶部的块序号（自检用）
    last_first_block: usize,
    /// 上一帧编辑区视口顶部行号（自检用）
    last_editor_line: usize,
    /// 上一帧"行号跳转"算出的像素（自检用）
    last_line_jump: Option<f32>,
    /// 上一帧收到的"跳到第几行"请求（自检用）
    last_line_req: Option<usize>,
    /// 上一帧编辑区 / 预览是否被程序化强制落位（自检用）
    last_forced_editor: bool,
    last_forced_preview: bool,
    /// 自检：逐帧记录滚动状态
    trace: Option<std::fs::File>,
    trace_frame: u64,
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

        // 命令行 / 自检开关（解析逻辑在 `selftest.rs`）
        let options = crate::selftest::parse(std::env::args().skip(1).collect());
        let shot = options.shot.clone().map(|path| ShotRequest {
            path,
            frame: 0,
            sent: false,
            min_frame: options.shot_at.unwrap_or(8),
            min_wait: options.shot_delay_ms.map(std::time::Duration::from_millis),
            started: std::time::Instant::now(),
        });
        let profile = options.profile.as_ref().map(|(frames, log)| Profile {
            frames: *frames,
            log: log.clone(),
            samples: Vec::new(),
            panes: Vec::new(),
            editor: Vec::new(),
            preview: Vec::new(),
        });
        let scroll_to = options.scroll_to;

        let mut app = Self {
            win_bg_done: false,
            tabs: Vec::new(),
            active: 0,
            next_tab_id: 1,
            untitled_seq: 0,
            autorender: true,
            theme: Theme::default(),
            cache: AssetCache::default(),
            find: FindState::default(),
            show_find: false,
            show_replace: false,
            sync: ScrollSync::fresh(),
            split: crate::split::SplitRatio::default(),
            view: match options.view.as_deref() {
                Some("source") => crate::view::ViewMode::Source,
                Some("preview") => crate::view::ViewMode::Preview,
                _ => crate::view::ViewMode::Split,
            },
            last_total_width: 0.0,
            last_editor_width: 0.0,
            drag_freeze: false,
            last_resize_at: None,
            resize_at: options.resize_at,
            sim_split_at: options.sim_split_at,
            status: font_note.clone(),
            font_note,
            shot,
            profile,
            last_editor_ms: 0.0,
            last_preview_ms: 0.0,
            shot_scroll: scroll_to,
            find_pending_jump: None,
            sim_edit_in: None,
            sim_scroll_editor: None,
            sim_user_editor: None,
        close_find_at: None,
        frame_no: 0,
        prev_find_open: false,
        input_active: false,
        sim_input: false,
            sim_user_preview: None,
            sim_scroll_to: None,
            trace: None,
            trace_frame: 0,
            last_first_block: 0,
            last_editor_line: 0,
            last_line_jump: None,
            last_line_req: None,
            last_forced_editor: false,
            last_forced_preview: false,
        };

        // 启动时不预建空白标签：没有文件参数就停在"欢迎/空状态"，
        // 由用户自己新建（Ctrl+N）或打开（Ctrl+O）。新建默认名也从 "Tab 1" 开始。
        for path in &options.files {
            app.open_path(path);
        }
        if options.new_doc {
            app.new_untitled();
        }
        app.sim_edit_in = options.sim_edit;
        app.sim_scroll_editor = options.sim_scroll_editor;
        app.sim_user_editor = options.sim_user_editor;
        app.sim_user_preview = options.sim_user_preview;
        app.close_find_at = options.close_find_at;
        if options.show_replace {
            app.show_replace = true;
        }
        if let Some(path) = options.trace_path.clone() {
            app.trace = std::fs::File::create(path).ok();
            use std::io::Write;
            if let Some(file) = app.trace.as_mut() {
                let _ = file.write_all(
                    b"frame,editor,editor_max,preview,forced_preview,preview_first_block,editor_top_line,preview_block_line,forced_editor,line_req,line_jump,hold,preview_to_line\n",
                );
            }
        }
        // 自检：直接跑一次查找并跳到指定命中（验证"双击结果跳转"的滚动）
        if let Some(query) = options.find_query.clone() {
            app.show_find = true;
            app.find.query = query;
            app.find.stale = true;
            app.find_pending_jump = Some(options.find_hit.unwrap_or(0));
        }
        app
    }

    fn push_tab(&mut self, doc: Document) -> usize {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let tab = Tab::new(id, doc, self.autorender);
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.sync = ScrollSync::fresh();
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
        self.sync = ScrollSync::fresh();
    }

    /// 切换浏览模式。
    ///
    /// 切换只改变"画哪几块"：文档、光标、滚动位置都不动。但要让两侧的滚动联动
    /// 停一会儿——宽度变化会引起重排，重排又会改变"视口顶部是哪个块"，
    /// 那种变化不能被当成用户滚动（否则切模式时画面会被对方拽走）。
    fn set_view(&mut self, mode: crate::view::ViewMode) {
        if self.view == mode {
            return;
        }
        self.view = mode;
        self.sync.editor_to_line = None;
        self.sync.preview_to_line = None;
        self.sync.editor_to_px = None;
        self.sync.preview_to_px = None;
        self.sync.hold = 6;
        self.status = match mode {
            crate::view::ViewMode::Split => "浏览模式：分栏".to_string(),
            crate::view::ViewMode::Source => "浏览模式：仅源码（Ctrl+P 切换）".to_string(),
            crate::view::ViewMode::Preview => "浏览模式：仅渲染（Ctrl+P 切换）".to_string(),
        };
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
        // Ctrl+P 循环切换浏览模式（分栏 → 仅源码 → 仅渲染）。
        // 用 Ctrl 组合而非 Shift+字母：后者是可输入字符，光标在编辑区时会把大写 P 吃掉。
        push(Modifiers::COMMAND, Key::P, Action::CycleView);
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
                    ui.separator();
                    ui.menu_button("浏览模式        Ctrl+P", |ui| {
                        for mode in [
                            crate::view::ViewMode::Split,
                            crate::view::ViewMode::Source,
                            crate::view::ViewMode::Preview,
                        ] {
                            let checked = self.view == mode;
                            let label = if mode == crate::view::ViewMode::Split {
                                "分栏（源码 + 渲染）"
                            } else {
                                mode.label()
                            };
                            if ui.radio(checked, label).clicked() {
                                actions.push(Action::SetView(mode));
                                ui.close();
                            }
                        }
                    });
                });
                ui.menu_button("标签", |ui| {
                    if ui.button("关闭当前标签    Ctrl+W").clicked() {
                        actions.push(Action::CloseTab(self.active));
                        ui.close();
                    }
                });
                ui.menu_button("帮助", |ui| {
                    ui.label(format!("Rust Markdown 编辑器 v{}", env!("CARGO_PKG_VERSION")));
                    // 构建时间取自 exe 自身的修改时间：用来确认"我现在跑的是不是最新构建"
                    if let Ok(exe) = std::env::current_exe() {
                        if let Ok(meta) = std::fs::metadata(&exe) {
                            if let Ok(modified) = meta.modified() {
                                let secs = modified
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map(|d| d.as_secs())
                                    .unwrap_or(0);
                                ui.label(egui::RichText::new(format!("构建：{secs}")).small());
                            }
                        }
                    }
                    ui.separator();
                    ui.label(egui::RichText::new("纯 Rust：egui + comrak + katex-rs + mermaid-svg + plantuml-core").small());
                    ui.label(egui::RichText::new("导出 HTML 自包含；PlantUML 不需要 Java").small());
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
        // 本帧是否算"用户在滚动本侧"：真实输入（滚轮/拖动/按键），或自检里的模拟滚动
        let user_input = self.input_active || self.sim_input;
        self.sim_input = false;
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
            let id = egui::Id::unique(("editor", self.tabs[index].id));
            if self.tabs[index].pending_focus_editor {
                self.tabs[index].pending_focus_editor = false;
                editor::set_selection(&ctx, id, start, end);
            } else {
                editor::set_selection_unfocused(&ctx, id, start, end);
            }
            // 同时把编辑区滚过去（选中位置落在视口中央）
            self.tabs[index].pending_editor_scroll = Some(start);
        }

        let autorender = self.autorender;
        self.sync.tick();
        let mut force_editor = self.sync.editor_to_px.take();
        let mut editor_jump_line = self.sync.editor_to_line.take();
        let simulate_editor = matches!(self.sim_scroll_to, Some((true, _)));
        if let Some((_, line)) = self.sim_scroll_to.filter(|(is_editor, _)| *is_editor) {
            self.sim_scroll_to = None;
            // 模拟用户把编辑区滚到这一行：算出像素直接落位，但不算"程序化强制"
            let lines = self.tabs[index].block_lines.clone();
            if let Some(y) = self.tabs[index].layout.y_of_line(&lines, line) {
                force_editor = Some(y.max(0.0));
            }
        }
        let mut forced_editor = (force_editor.is_some() && !simulate_editor)
            || editor_jump_line.is_some();

        if let Some(offset) = self.shot_scroll.take() {
            self.tabs[index].scroll_preview = offset;
            self.sync.preview_to_px = Some(offset);
        }
        let mut jump_next: Option<f32> = None;
        let mut line_jump_next: Option<f32> = None;
        let jump_target = self.tabs[index].pending_editor_scroll.take();
        if jump_target.is_some() {
            // 跳转优先：本帧不能再受滚动同步的强制偏移，否则 jump 会被覆盖
            force_editor = None;
            self.sync.editor_to_px = None;
            self.sync.editor_to_line = None;
            editor_jump_line = None;
            // 跳转后静音 4 帧，让联动别把编辑区拉回去
            self.sync.hold = 4;
            forced_editor = true;
        }
        let mut editor_metrics = (0.0f32, 0.0f32);
        let mut editor_top_line = 0usize;
        let mut tab_editor_offset = 0.0f32;
        let mut edited = false;
        // 左右分栏：默认 1:1，窗口缩放时按同一比例跟随（用户拖过分隔条后按他的比例）。
        // egui 的 Panel 只持久化像素宽度、不会随窗口缩放按比例走，所以每帧算一次目标宽度写回去。
        let total_width = ui.available_width();
        let area_left = ui.available_rect_before_wrap().left();
        let (show_editor, show_preview) = self.view.shows();
        let panel_id = ui.scope_id().with("editor-panel");
        let resize_id = panel_id.with("__resize");
        let divider = ui.read_response(resize_id);
        if show_preview && divider.as_ref().is_some_and(|r| r.double_clicked()) {
            self.split.reset();
        }
        self.last_total_width = total_width;
        // 仅源码模式：编辑区占满整窗（不留分隔条，也不参与分栏比例）
        let split_width = if show_preview {
            self.split.width_for(total_width)
        } else {
            total_width
        };
        self.split.mark_applied(split_width);
        // 拖动/缩放期间冻结排版：指针按着且宽度在本帧变化 → 编辑区沿用旧 galley、
        // 预览沿用旧宽度，两边都不重排。松手后（指针抬起）自动解冻，届时才真重排一次。
        // 松手后 Windows 还会补送几次 WM_SIZE（实测拖一次边缘会分 3 次到达），
        // 一次拖边 Windows 会补送多次 WM_SIZE，若每次都重排就是 3 × 500 ms。
        // 沉降期按**时间**算（见下面 SETTLE）：宽度再变就把计时续上，真正重排只发生一次。
        let width_changed = (split_width - self.last_editor_width).abs() > 0.5;
        let pointer_down = ui.ctx().input(|i| i.pointer.primary_down());
        let now = std::time::Instant::now();
        if width_changed {
            self.last_resize_at = Some(now);
        }
        // 冻结条件（按时间，不按帧）：
        //   1) 宽度刚变过（250 ms 内）——把一串 WM_SIZE 合并成一次重排
        //   2) 指针按着 —— 用户正在拖分隔条
        // 拖窗口边缘时 egui 看不到指针按下（系统模态循环拿走了鼠标），所以靠 1)。
        const SETTLE: std::time::Duration = std::time::Duration::from_millis(250);
        self.drag_freeze = pointer_down
            || self
                .last_resize_at
                .is_some_and(|t| now.duration_since(t) < SETTLE);
        self.last_editor_width = split_width;
        if self.drag_freeze {
            // 窗口每次收到 WM_SIZE 都立刻按新尺寸重画一遍。
            // 不请求的话，一次拖边里会有若干帧"窗口已变大、画面还按旧尺寸"，
            // 新暴露的部分就会露出清屏色（以前是近黑，见 clear_color 的注释）。
            ui.ctx().request_repaint();
        }
        if let Some(mut state) = egui::containers::panel::PanelState::load(ui.ctx(), panel_id) {
            state.outer_rect = egui::Rect::from_min_size(
                state.outer_rect.min,
                egui::vec2(split_width, state.outer_rect.height()),
            );
            ui.ctx()
                .data_mut(|data| data.insert_persisted(panel_id, state));
        }
        let editor_start = std::time::Instant::now();
        {
            let tab = &mut self.tabs[index];
            if show_editor {
                egui::Panel::left("editor-panel")
                    .resizable(show_preview)
                    .min_size(crate::split::MIN_PANE)
                    .default_size(split_width)
                    .show(ui, |ui| {
                    ui.painter().rect_filled(
                        ui.available_rect_before_wrap(),
                        0.0,
                        egui::Color32::from_rgb(0xfa, 0xfa, 0xfa),
                    );
            // 查找命中高亮：只在查找面板打开、且命中数量与文本规模都可控时做
            // （参考 VNote 的 SearchConfig 上底色，但上千处命中时自定义 layouter 的重排开销不划算）
            let highlights: Vec<editor::Highlight> = if self.show_find || self.show_replace {
                const MAX_HIGHLIGHTS: usize = 400;
                const MAX_TEXT: usize = 400_000;
                if self.find.query.is_empty() || self.find.matches.len() > MAX_HIGHLIGHTS
                    || tab.doc.text.len() > MAX_TEXT
                {
                    Vec::new()
                } else {
                    self.find
                        .matches
                        .iter()
                        .enumerate()
                        .map(|(index, hit)| editor::Highlight {
                            start: search::byte_to_char(&tab.doc.text, hit.start),
                            end: search::byte_to_char(&tab.doc.text, hit.end),
                            current: index == self.find.index,
                        })
                        .collect()
                }
            } else {
                Vec::new()
            };
                    // 高亮版本：命中集合或当前命中变了就必须重排（颜色不同）
                    let mut hv = std::collections::hash_map::DefaultHasher::new();
                    {
                        use std::hash::{Hash, Hasher};
                        self.find.matches.len().hash(&mut hv);
                        self.find.index.hash(&mut hv);
                        tab.highlight_version = hv.finish();
                    }
                    let out = editor::show(
                        ui,
                        &mut tab.doc.text,
                        egui::Id::unique(("editor", tab.id)),
                        force_editor,
                        jump_target,
                        editor_jump_line,
                        &highlights,
                        &tab.editor_layout,
                        tab.text_version,
                        tab.highlight_version,
                        self.drag_freeze,
                    );
                    edited = out.changed;
                    if edited {
                        // 正文变了：galley 缓存失效（下一帧必须重排）
                        tab.text_version = tab.text_version.wrapping_add(1);
                    }
                    tab.scroll_editor = out.offset;
                    tab.scroll_max = out.max_offset;
                    editor_top_line = out.top_line;
                    if let Some(wanted) = out.jump_offset {
                        // 下一帧用精确偏移落位（vertical_scroll_offset 是直接赋值，不受动画/光标跟随影响）
                        jump_next = Some(wanted);
                    }
                    self.last_line_req = editor_jump_line;
                    self.last_line_jump = out.line_jump_offset;
                    if let Some(wanted) = out.line_jump_offset {
                        line_jump_next = Some(wanted);
                    }
                    editor_metrics = (out.offset, out.max_offset);
                    tab_editor_offset = out.offset;
                });
                // 只在**用户拖拽分隔条**时改变比例：这里读的是本帧刚产生的响应，
                // 用指针位置换算宽度（egui 拖动过程中不写 PanelState，读状态会读到旧值）。
                // 窗口四边/四角怎么拖都不会走到这里，所以默认的 1:1 不会被窗口缩放改掉。
                if show_preview && self.view == crate::view::ViewMode::Split {
                    if let Some(resp) = ui.read_response(resize_id) {
                        if resp.dragged() || resp.drag_stopped() {
                            if let Some(pos) = resp.interact_pointer_pos() {
                                self.split.adopt_user_width(pos.x - area_left, total_width);
                            }
                        }
                    }
                }
            }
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
                let (blocks, lines) = md_core::parse_with_lines(&tab.doc.text);
                tab.blocks = blocks;
                tab.block_lines = lines;
                tab.needs_parse = false;
                tab.parse_due = None;
                tab.revision = tab.revision.wrapping_add(1);
                tab.layout.invalidate();
                // 重排会重置预览高度缓存（先估算、再逐步测准），滚动量在接下来若干帧里一直在变。
                // 这期间不能让"预览动了 → 编辑区跟着动"的联动生效，否则用户一敲字整窗就被拖着滚。
                self.sync.hold = 8;
                self.sync.editor_to_line = None;
                self.sync.preview_to_line = None;
            } else if let Some(at) = due {
                let wait = at.saturating_duration_since(std::time::Instant::now());
                ctx.request_repaint_after(wait);
            }
        }

        if let Some(wanted) = jump_next.or(line_jump_next) {
            self.sync.editor_to_px = Some(wanted);
            self.sync.hold = 4;
            forced_editor = true;
            ctx.request_repaint();
        }
        // 编辑区滚了 → 按行号推预览（VNote 的 syncEditorPositionToPreview）。
        // 本帧若是我们自己强制落位（force_editor / 行号跳转），就不算用户滚动。
        if editor_top_line > 0 {
            let moved = (tab_editor_offset - self.sync.prev_editor_offset).abs() > 0.5;
            self.sync.prev_editor_offset = tab_editor_offset;
            let line_changed = editor_top_line != self.sync.prev_editor_line;
            self.sync.prev_editor_line = editor_top_line;
            // 用户滚动 = 滚动量变了、顶部行号也变了、且不是我们程序化挪的
            if !forced_editor && moved && line_changed && self.sync.hold == 0 && user_input {
                self.sync.editor_scrolled(editor_top_line);
            }
        }
        self.last_editor_ms = editor_start.elapsed().as_secs_f32() * 1000.0;
        let preview_start = std::time::Instant::now();
        // 目标行号 → 预览里的像素 y（二分最后一个起始行 <= 目标的块）
        let mut force_preview = self.sync.preview_to_px.take();
        let simulate_preview = matches!(self.sim_scroll_to, Some((false, _)));
        if let Some((_, line)) = self.sim_scroll_to.filter(|(is_editor, _)| !*is_editor) {
            self.sim_scroll_to = None;
            let lines = self.tabs[index].block_lines.clone();
            if let Some(y) = self.tabs[index].layout.y_of_line(&lines, line) {
                force_preview = Some(y.max(0.0));
            }
        }
        let mut forced_preview = force_preview.is_some() && !simulate_preview;
        if let Some(line) = self.sync.preview_to_line {
            // 显式的像素请求（查找跳转 / --scroll 自检）优先，别被同帧的联动覆盖
            if force_preview.is_none() {
                // 高度缓存要等第一帧预览画过才有；没准备好就留到下帧再落位（丢掉会永远停在原地）
                let lines = self.tabs[index].block_lines.clone();
                if let Some(y) = self.tabs[index].layout.y_of_line(&lines, line) {
                    force_preview = Some(y);
                }
            }
            if force_preview.is_some() {
                self.sync.preview_to_line = None;
                forced_preview = true;
                ctx.request_repaint();
            }
        }
        let mut preview_metrics = (0.0f32, 0.0f32);
        let mut preview_first_block = 0usize;
        {
            let theme = self.theme.clone();
            let cache = &mut self.cache;
            let tab = &mut self.tabs[index];
            let base_dir = tab
                .doc
                .path
                .as_ref()
                .and_then(|path| path.parent().map(Path::to_path_buf));
            // 仅源码模式：不画预览、也不测量。此前这里照常跑，每帧白烧 8 ms 的测准预算
            // （18 462 个块、连扫 139 帧），而用户根本看不到结果。
            if show_preview {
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
                    let frame = preview::show(
                        ui,
                        &tab.blocks,
                        &mut cx,
                        &mut tab.layout,
                        tab.revision,
                        self.drag_freeze,
                    );
                    anchor_delta = frame.anchor_delta;
                    preview_first_block = frame.first_block;
                });
                let offset = output.state.clamped_offset().y;
                // 测量让视口上方变高/变矮时，补偿滚动量（画面不跳）
                if anchor_delta.abs() > 0.5 {
                    // 纯校正：顶部块没变，不会触发联动，所以不必标记成"程序化滚动"
                    self.sync.preview_to_px = Some((offset + anchor_delta).max(0.0));
                }
                tab.scroll_preview = offset;
                preview_metrics = (
                    offset,
                    (output.content_size.y - output.inner_rect.height()).max(0.0),
                );
            });
            }
        }
        self.last_editor_line = editor_top_line;
        self.last_forced_editor = forced_editor;
        self.last_forced_preview = forced_preview;
        self.last_first_block = preview_first_block;
        self.last_preview_ms = preview_start.elapsed().as_secs_f32() * 1000.0;
        let _ = (editor_metrics, preview_metrics);
        // 预览滚了 → 按"顶部块对应的源码行"推编辑区。同理，被强制落位的帧不算用户滚动。
        let preview_line = self
            .tabs
            .get(index)
            .and_then(|tab| tab.block_lines.get(preview_first_block).copied());
        if let Some(line) = preview_line {
            let preview_offset = preview_metrics.0;
            self.sync.prev_preview_offset = preview_offset;
            let line_changed = line != self.sync.prev_preview_line;
            self.sync.prev_preview_line = line;
            if !forced_preview && line_changed && self.sync.hold == 0 && user_input {
                self.sync.preview_scrolled(line);
            }
        }
    }

    /// 取编辑区当前选中的文字（没有选区或选区太大就返回 None）。
    fn editor_selection(&self, ctx: &egui::Context) -> Option<String> {
        let tab = self.tabs.get(self.active.min(self.tabs.len().saturating_sub(1)))?;
        let text = tab.doc.text.as_str();
        let id = egui::Id::unique(("editor", tab.id)).with("text");
        let state = egui::widgets::text_edit::TextEditState::load(ctx, id)?;
        let range = state.cursor.char_range()?;
        // egui 0.38 用 `CharIndex(pub usize)` 包装字符下标，取 .0 拿回 usize
        let start = range.primary.index.0.min(range.secondary.index.0);
        let end = range.primary.index.0.max(range.secondary.index.0);
        if start == end {
            return None;
        }
        let chars: Vec<char> = text.chars().collect();
        if end > chars.len() || end - start > 200 {
            return None;
        }
        Some(chars[start..end].iter().collect())
    }

    /// 查找定位后，让预览也滚到命中那一行附近（按行号锚定，不按比例）。
    fn follow_find_line(&mut self) {
        if let Some(line) = self.find.current_line() {
            // 命中行上方留一点余量，看起来更自然
            let target = line.saturating_sub(2).max(1);
            self.sync.preview_to_line = Some(target);
            self.sync.hold = 4;
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status-bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(&self.status).small());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !self.view.status().is_empty() {
                        ui.label(egui::RichText::new(self.view.status()).small().weak());
                    }
                    if self.split.user_adjusted() && self.view.shows().1 {
                        let left = (self.split.ratio() * 100.0).round();
                        ui.label(
                            egui::RichText::new(format!(
                                "分栏 {:.0}:{:.0}（双击分隔条恢复 1:1）",
                                left,
                                100.0 - left
                            ))
                            .small()
                            .weak(),
                        );
                    }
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

    fn find_panel(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if !self.show_find && !self.show_replace {
            return;
        }
        if self.tabs.is_empty() {
            return;
        }
        let active = self.active.min(self.tabs.len() - 1);
        // 不再 clone 整篇文本（3.57 MB × 2/帧的纯浪费）。refresh 借 &self.find 与 &self.tabs，
        // 是不同字段，可以直接并存。
        if self.find.stale {
            self.find.refresh(&self.tabs[active].doc.text);
        }
        if let Some(hit) = self.find_pending_jump.take() {
            self.find.select(hit);
            let range = {
                let text = self.tabs[active].doc.text.as_str();
                self.find.current_char_range(text)
            };
            if let Some((start, end)) = range {
                self.tabs[active].pending_selection = Some((start, end));
                self.tabs[active].pending_focus_editor = true;
            }
            self.follow_find_line();
        }
        // 编辑区当前选中的文字（打开查找面板时预填，VNote 的做法）
        let seed = self.editor_selection(&ctx);
        let output = dialogs::show(
            ui,
            &mut self.find,
            &mut self.show_find,
            &mut self.show_replace,
            seed.as_deref(),
        );
        let mut current_range = None;
        if output.next {
            let total = self.find.matches.len();
            if total > 0 {
                self.find.select((self.find.index + 1) % total);
            }
            current_range = Some(());
        }
        if output.prev {
            let total = self.find.matches.len();
            if total > 0 {
                self.find.select((self.find.index + total - 1) % total);
            }
            current_range = Some(());
        }
        if let Some(index) = output.go_to {
            self.find.select(index);
            self.tabs[self.active].pending_focus_editor = output.jump_focus_editor;
            current_range = Some(());
        }
        if current_range.is_some() {
            let range = {
                let text = self.tabs[self.active].doc.text.as_str();
                self.find.current_char_range(text)
            };
            if let Some((start, end)) = range {
                self.tabs[self.active].pending_selection = Some((start, end));
            }
            self.follow_find_line();
        }
        if output.replace_one {
            // 只为"一处"构造新串：不再整篇 clone，直接拼接三段
            let range = {
                let text = self.tabs[self.active].doc.text.as_str();
                self.find.current_char_range(text)
            };
            if let Some((start, end)) = range {
                let replacement = self.find.replacement.clone();
                let tab = &mut self.tabs[self.active];
                let text = &tab.doc.text;
                let start_byte = search::char_to_byte(text, start);
                let end_byte = search::char_to_byte(text, end);
                let mut new_text = String::with_capacity(text.len() + replacement.len());
                new_text.push_str(&text[..start_byte]);
                new_text.push_str(&replacement);
                new_text.push_str(&text[end_byte..]);
                tab.doc.text = new_text;
                tab.doc.dirty = true;
                tab.needs_parse = true;
                tab.text_version = tab.text_version.wrapping_add(1);
                self.find.refresh(&self.tabs[self.active].doc.text);
                self.status = "已替换 1 处".to_string();
                if output.replace_and_find {
                    // VNote 的 replaceAndFind：替换后直接跳到下一处，方便连续替换
                    let total = self.find.matches.len();
                    if total > 0 {
                        let range = {
                            let text = self.tabs[self.active].doc.text.as_str();
                            self.find.current_char_range(text)
                        };
                        if let Some((start, end)) = range {
                            self.tabs[self.active].pending_selection = Some((start, end));
                        }
                        self.follow_find_line();
                    }
                }
            }
        }
        if output.replace_all {
            let replaced = search::replace_all_with(
                &self.tabs[self.active].doc.text,
                &self.find.query,
                self.find.options(),
                &self.find.replacement,
            );
            match replaced {
                Ok(new_text) => {
                    let count = self.find.matches.len();
                    let tab = &mut self.tabs[self.active];
                    tab.doc.text = new_text;
                    tab.doc.dirty = true;
                    tab.needs_parse = true;
                    tab.text_version = tab.text_version.wrapping_add(1);
                    self.find.refresh(&self.tabs[self.active].doc.text);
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
                        self.sync = ScrollSync::fresh();
                    }
                }
                Action::SetView(mode) => {
                    self.set_view(mode);
                }
                Action::CycleView => {
                    let next = self.view.next();
                    self.set_view(next);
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
                        let (blocks, lines) = md_core::parse_with_lines(&tab.doc.text);
                tab.blocks = blocks;
                tab.block_lines = lines;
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
    /// 清屏色必须是界面底色。
    ///
    /// eframe 默认返回 `rgba(12,12,12,180)`（近黑）。窗口缩放时那条"刚暴露、还没画"
    /// 的区域就会露出这个颜色——用户看到的"拖拽黑影"就是它。
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    /// 不持久化 egui 内存。
    ///
    /// eframe 默认 `true`，会把每个 `ScrollArea` 的偏移一起存到
    /// `%APPDATA%\rust-markdown-editor`，下次启动原样恢复——打开一篇新文档却停在上次
    /// 那篇的滚动位置，既反直觉又会让"按行同步"的初值不可控。窗口尺寸仍由 eframe 自己持久化。
    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if !self.win_bg_done {
            self.win_bg_done = true;
            // 让 Windows 用界面底色擦除"拖动窗口时新暴露"的那条客户区。
            // 不设的话，系统接管缩放期间那片区域是未定义的，合成后表现为纯黑（拖拽黑影）。
            #[cfg(windows)]
            crate::winbg::set_light_background("Rust Markdown 编辑器", (0xF0, 0xF1, 0xF2));
        }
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
        self.frame_no = self.frame_no.saturating_add(1);
        // 面板开关会让编辑器/预览的宽度变一次，从而整片重排——重排会改变
        // "视口顶部是哪个块/哪一行"，这不是用户在滚动。这里把它和输入状态一起算清楚，
        // 避免"关掉查找面板，编辑区被预览按新布局拽走"这类假联动。
        let find_open = self.show_find || self.show_replace;
        if find_open != self.prev_find_open {
            self.prev_find_open = find_open;
            self.sync.hold = 6;
            self.sync.editor_to_px = None;
            self.sync.preview_to_px = None;
            self.sync.editor_to_line = None;
            self.sync.preview_to_line = None;
        }
        self.input_active = ctx.input(|i| {
            i.smooth_scroll_delta.y.abs() > 0.0
                || i.pointer.any_down()
                || i.events.iter().any(|e| matches!(e, egui::Event::Key { .. }))
        });
        // 自检：模拟"用户拖过分隔条"——直接把持久化的面板宽度改掉，
        // 下一帧 observe() 会发现它和本程序写入的值不一致，从而采纳新比例
        if let Some((at, width)) = self.sim_split_at {
            if self.frame_no >= at {
                self.sim_split_at = None;
                let panel_id = ui.scope_id().with("editor-panel");
                if let Some(mut state) = egui::containers::panel::PanelState::load(&ctx, panel_id) {
                    state.outer_rect = egui::Rect::from_min_size(
                        state.outer_rect.min,
                        egui::vec2(width, state.outer_rect.height()),
                    );
                    ctx.data_mut(|data| data.insert_persisted(panel_id, state));
                }
                self.status = format!("自检：模拟拖动分隔条到 {width:.0}px");
            } else {
                self.sim_split_at = Some((at, width));
            }
        }
        // 自检：到点改变窗口尺寸（等价于用户拖动窗口边框）
        if let Some((at, size)) = self.resize_at {
            if self.frame_no >= at {
                self.resize_at = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(size[0], size[1])));
                self.status = format!("自检：窗口改为 {:.0}x{:.0}", size[0], size[1]);
            } else {
                self.resize_at = Some((at, size));
            }
        }
        // 自检：到点关闭查找面板
        if let Some(at) = self.close_find_at.take() {
            if self.frame_no >= at {
                self.show_find = false;
                self.show_replace = false;
            } else {
                self.close_find_at = Some(at);
            }
        }
        // 查找面板是停靠式（右侧），必须在编辑器/预览面板之前创建，布局才分得开
        self.find_panel(ui);
        let panes_start = std::time::Instant::now();
        self.panes(ui);
        let panes_ms = panes_start.elapsed().as_secs_f32() * 1000.0;
        self.apply_actions(&ctx, actions);

        // 自检：模拟用户滚动某一侧——把该侧直接挪到目标行，但**不**标记成程序化滚动，
        // 让"滚动量变化 → 联动"这条真实链路自己去跑。
        if let Some(line) = self.sim_user_editor.take() {
            self.sim_scroll_to = Some((true, line));
            self.sim_input = true;
            ctx.request_repaint();
        }
        if let Some(line) = self.sim_user_preview.take() {
            self.sim_scroll_to = Some((false, line));
            self.sim_input = true;
            ctx.request_repaint();
        }

        // 自检：让编辑区滚到指定像素，观察预览是否按行跟随
        if let Some(px) = self.sim_scroll_editor.take() {
            self.sync.editor_to_px = Some(px);
            ctx.request_repaint();
        }

        // 自检：模拟一次"敲字"（等价于用户在编辑区插入文本）
        if let Some(left) = self.sim_edit_in.as_mut() {
            if *left > 0 {
                *left -= 1;
            }
            if *left == 0 {
                self.sim_edit_in = None;
                let index = self.active.min(self.tabs.len().saturating_sub(1));
                if let Some(tab) = self.tabs.get_mut(index) {
                    // 插在"当前视口附近"：用编辑器滚动位置粗略换算字符偏移
                    let approx = (tab.scroll_editor * 2.0) as usize;
                    let mut at = approx.min(tab.doc.text.len());
                    while at > 0 && !tab.doc.text.is_char_boundary(at) {
                        at -= 1;
                    }
                    tab.doc.text.insert_str(at, "插入一个字符");
                tab.text_version = tab.text_version.wrapping_add(1);
                    tab.doc.dirty = true;
                    tab.needs_parse = true;
                    tab.parse_due = Some(std::time::Instant::now());
                }
                ctx.request_repaint();
            }
        }

        // 自检：逐帧记录滚动状态（观察编辑后窗口有没有被拖走）
        if self.trace.is_some() {
            use std::io::Write;
            let index = self.active.min(self.tabs.len().saturating_sub(1));
            let (editor, editor_max, preview, top_line, block_line) = self
                .tabs
                .get(index)
                .map(|tab| {
                    (
                        tab.scroll_editor,
                        tab.scroll_max,
                        tab.scroll_preview,
                        self.last_editor_line,
                        tab.block_lines
                            .get(self.last_first_block)
                            .copied()
                            .unwrap_or(0),
                    )
                })
                .unwrap_or((0.0, 0.0, 0.0, 0, 0));
            self.trace_frame += 1;
            let line = format!(
                "{},{:.1},{:.1},{:.1},{},{},{},{},{},{:?},{:?},{},{:?}\n",
                self.trace_frame,
                editor,
                editor_max,
                preview,
                self.last_forced_preview as u8,
                self.last_first_block,
                top_line,
                block_line,
                self.last_forced_editor as u8,
                self.last_line_req,
                self.last_line_jump,
                self.sync.hold,
                self.sync.preview_to_line
            );

            if let Some(file) = self.trace.as_mut() {
                let _ = file.write_all(line.as_bytes());
            }
        }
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
        let time_ready = shot
            .min_wait
            .is_none_or(|wait| shot.started.elapsed() >= wait);
        let settling = shot.frame < shot.min_frame.max(8) || !time_ready || self.cache.has_pending();
        // 指定了真实等待时间时按时间算，不能再被 240 帧的上限提前打断；
        // 但保留一个硬上限（等待时长的基础上再加 20 秒），避免后台渲染卡住时永远不退。
        let frame_cap = if shot.min_wait.is_some() { u32::MAX } else { 240 };
        let give_up = shot
            .min_wait
            .is_some_and(|wait| shot.started.elapsed() > wait + std::time::Duration::from_secs(20));
        if settling && !give_up && shot.frame < frame_cap {
            ctx.request_repaint();
            return;
        }
        if shot.sent {
            ctx.request_repaint();
            return;
        }
        shot.sent = true;
        let path = shot.path.clone();
        // 同时写一份状态说明（自检用）：编辑区滚动位置、当前命中序号等
        let state_path = path.with_extension("txt");
        let mut note = String::new();
        if let Some(tab) = self.tabs.get(self.active) {
            note.push_str(&format!("editor_scroll={:.1}\n", tab.scroll_editor));
            note.push_str(&format!("editor_max={:.1}\n", tab.scroll_max));
            note.push_str(&format!("preview_scroll={:.1}\n", tab.scroll_preview));
            note.push_str(&format!("title={}\n", tab.doc.display_title()));
        }
        note.push_str(&format!(
            "split_ratio={:.4}\nsplit_width={:.1}\n",
            self.split.ratio(),
            self.split.width_for(self.last_total_width)
        ));
        note.push_str(&format!("split_total={:.1}\n", self.last_total_width));        note.push_str(&format!(
            "view={}\n",
            match self.view {
                crate::view::ViewMode::Split => "split",
                crate::view::ViewMode::Source => "source",
                crate::view::ViewMode::Preview => "preview",
            }
        ));
        note.push_str(&format!(
            "find_query={}\nfind_index={}\nfind_total={}\n",
            self.find.query,
            self.find.index + 1,
            self.find.matches.len()
        ));
        if let Some((start, end)) = self.find.current_char_range(
            self.tabs
                .get(self.active)
                .map(|tab| tab.doc.text.as_str())
                .unwrap_or(""),
        ) {
            note.push_str(&format!("find_char_range={start}..{end}\n"));
        }
        if let Some(row) = self.find.current_row() {
            note.push_str(&format!("find_line={}\n", row));
        }
        // 编辑区 galley 缓存的命中/未命中次数（验证"切标签、切模式不再重排"用）
        if let Some(tab) = self.tabs.get(self.active) {
            let (hits, misses) = tab.editor_layout.stats();
            note.push_str(&format!("editor_cache_hits={hits}\neditor_cache_misses={misses}\n"));
            note.push_str(&format!("editor_cache_ready={}\n", tab.editor_layout.is_ready()));
            note.push_str(&format!("text_version={}\n", tab.text_version));
        }
        let _ = std::fs::write(&state_path, note);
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
