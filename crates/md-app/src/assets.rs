//! 位图资源缓存：公式 / 图表 / 图片 → egui 纹理。
//!
//! 旧版把这些交给浏览器（KaTeX 的 DOM、mermaid 的 SVG、img 标签）。原生渲染没有浏览器，
//! 所以这里负责把 Rust 内核产出的像素上传成 GPU 纹理，并按"内容哈希"缓存。
//!
//! 参考 VNote（`src/widgets/editors/previewhelper.h`）的两条做法：
//!
//! * **渲染放到工作线程**。公式/图表光栅化是纯 CPU 活（katex-rs 排版 + resvg 光栅化），
//!   在 UI 线程里做会让"公式密集的一屏"一次卡 150 ms 以上。现在请求即返回，
//!   渲染中先用**尺寸精确的占位**（尺寸来自 KaTeX 的排版结果，不含位图），
//!   结果回来再换成真图——布局尺寸不变，画面不跳。
//! * **LRU 上限**。VNote 用 `LruCache<QString, GraphPreviewData>` 兜住内存；这里按
//!   插入顺序淘汰，避免翻遍一篇长笔记后把上千张纹理全留在显存里。

use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};

use eframe::egui;
use md_core::{Bitmap, DiagramKind};

/// 各类资源保留的条目上限（超出按插入顺序淘汰最旧的）。
const MATH_CAP: usize = 320;
const DIAGRAM_CAP: usize = 48;
const IMAGE_CAP: usize = 64;
const CODE_CAP: usize = 64;

/// 已上传的一张纹理。
#[derive(Clone)]
pub struct Loaded {
    pub texture: egui::TextureHandle,
    /// 逻辑尺寸（点），已按 `pixels_per_point` 折算
    pub size: egui::Vec2,
    /// 基线距图片顶部的距离（点）——公式才有，用于和正文基线对齐
    pub baseline: Option<f32>,
}

/// 公式的一次请求结果。
pub enum MathOutcome {
    /// 已就绪
    Ready(Loaded),
    /// 正在后台渲染；`size` / `ascent` 是 KaTeX 排版给出的**精确**尺寸（逻辑点），
    /// 调用方据此占位，等结果回来不会引起布局变化。
    Pending { size: egui::Vec2, ascent: f32 },
    /// 渲染失败（公式语法错误等）
    Failed(String),
}

enum Entry {
    Ready(Loaded),
    Failed(String),
}

/// 图表的一次请求结果。
pub enum DiagramOutcome {
    /// 已就绪
    Ready(Loaded),
    /// 正在后台光栅化。`size` 来自**同步**跑完的排版结果，是精确尺寸，
    /// 调用方据此占位，结果回来不会引起块高变化。
    Pending { size: egui::Vec2 },
    /// 渲染失败（语法错误等）
    Failed(String),
}

/// 一张图片的请求结果。
pub enum ImageOutcome {
    Ready(Loaded),
    /// 正在后台解码：`size` 来自图片头部（精确），据此占位，结果回来不会跳布局
    Pending { size: egui::Vec2 },
    Failed(String),
}

/// 一个公式渲染任务。
type MathJob = (u64, String, bool, f64, (u8, u8, u8));

/// 一个图片解码任务：(缓存键, 原始字节, 纹理最大边)。
/// 4K 截图按原分辨率上传会一口气吃掉几十 MB 显存，这里按最大边降采样，
/// 但**显示尺寸仍按原始像素算**，所以版面不会变。
type ImageJob = (u64, Vec<u8>, u32);

/// 纹理最大边（像素）。
const IMAGE_MAX_SIDE: u32 = 2048;

/// 极简工作线程池：UI 线程投任务，工作线程回结果。
struct Pool {
    jobs: Sender<MathJob>,
    results: Receiver<(u64, Result<Bitmap, String>)>,
}

impl Pool {
    fn new() -> Self {
        let threads = std::thread::available_parallelism()
            .map(|count| count.get().clamp(1, 4))
            .unwrap_or(2);
        let (job_tx, job_rx) = std::sync::mpsc::channel::<MathJob>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        let (res_tx, res_rx) = std::sync::mpsc::channel();
        for index in 0..threads {
            let rx = Arc::clone(&job_rx);
            let tx = res_tx.clone();
            std::thread::Builder::new()
                .name(format!("md-math-{index}"))
                .spawn(move || loop {
                    let job = {
                        let guard = match rx.lock() {
                            Ok(guard) => guard,
                            Err(_) => break,
                        };
                        guard.recv()
                    };
                    let Ok((key, tex, display, px, color)) = job else {
                        break; // 发送端已释放
                    };
                    let result = md_core::mathimg::render(&tex, display, px, color);
                    if tx.send((key, result)).is_err() {
                        break;
                    }
                })
                .ok();
        }
        Self {
            jobs: job_tx,
            results: res_rx,
        }
    }
}

/// 图片解码线程池。图片动辄几十万字节、解码几十毫秒，放 UI 线程会让滚动一顿一顿。
struct ImagePool {
    jobs: Sender<ImageJob>,
    results: Receiver<(u64, Result<(Bitmap, (u32, u32)), String>)>,
}

impl ImagePool {
    fn new() -> Self {
        let threads = std::thread::available_parallelism()
            .map(|count| count.get().clamp(1, 3))
            .unwrap_or(1);
        let (job_tx, job_rx) = std::sync::mpsc::channel::<ImageJob>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        let (res_tx, res_rx) = std::sync::mpsc::channel();
        for index in 0..threads {
            let rx = Arc::clone(&job_rx);
            let tx = res_tx.clone();
            std::thread::Builder::new()
                .name(format!("md-image-{index}"))
                .spawn(move || loop {
                    let job = {
                        let guard = match rx.lock() {
                            Ok(guard) => guard,
                            Err(_) => break,
                        };
                        guard.recv()
                    };
                    let Ok((key, bytes, max_side)) = job else {
                        break;
                    };
                    let result = md_core::image::bitmap_from_bytes(&bytes).map(|bitmap| {
                        let original = (bitmap.width, bitmap.height);
                        (shrink_for_texture(bitmap, max_side), original)
                    });
                    if tx.send((key, result)).is_err() {
                        break;
                    }
                })
                .ok();
        }
        Self {
            jobs: job_tx,
            results: res_rx,
        }
    }
}

/// 一个图表光栅化任务：(缓存键, SVG 文本, 缩放)。
type DiagramJob = (u64, String, f32);

/// 图表光栅化线程池。排版 + 生成 SVG 很快（实测 0.1–0.3 ms），大头是 resvg 光栅化
/// （6–7 ms @2x）：一张饼图放 UI 线程就是一次掉帧。
struct DiagramPool {
    jobs: Sender<DiagramJob>,
    results: Receiver<(u64, Result<Bitmap, String>)>,
}

impl DiagramPool {
    fn new() -> Self {
        let threads = std::thread::available_parallelism()
            .map(|count| count.get().clamp(1, 2))
            .unwrap_or(1);
        let (job_tx, job_rx) = std::sync::mpsc::channel::<DiagramJob>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        let (res_tx, res_rx) = std::sync::mpsc::channel();
        for index in 0..threads {
            let rx = Arc::clone(&job_rx);
            let tx = res_tx.clone();
            std::thread::Builder::new()
                .name(format!("md-diagram-{index}"))
                .spawn(move || loop {
                    let job = {
                        let guard = match rx.lock() {
                            Ok(guard) => guard,
                            Err(_) => break,
                        };
                        guard.recv()
                    };
                    let Ok((key, svg, scale)) = job else {
                        break;
                    };
                    let result = md_core::diagram::rasterize_svg(&svg, scale);
                    if tx.send((key, result)).is_err() {
                        break;
                    }
                })
                .ok();
        }
        Self {
            jobs: job_tx,
            results: res_rx,
        }
    }
}

#[derive(Default)]
pub struct AssetCache {
    math: HashMap<u64, Entry>,
    diagrams: HashMap<u64, Entry>,
    images: HashMap<u64, Entry>,
    /// 代码高亮结果（syntect 每帧重跑很贵：KATEX 文件 33 个代码块同屏，预览 1.36 ms 是 EIT 的 3 倍）
    code: HashMap<u64, std::sync::Arc<Vec<Vec<md_core::highlight::Span>>>>,
    code_order: VecDeque<u64>,
    /// 插入顺序，供淘汰使用
    math_order: VecDeque<u64>,
    diagram_order: VecDeque<u64>,
    image_order: VecDeque<u64>,
    /// 正在后台渲染的公式：key → 精确占位尺寸
    pending: HashMap<u64, (egui::Vec2, f32)>,
    pool: Option<Pool>,
    /// 正在后台解码的图片：key → 占位尺寸
    pending_images: HashMap<u64, egui::Vec2>,
    image_pool: Option<ImagePool>,
    /// 正在后台光栅化的图表：key → 占位尺寸（点）
    pending_diagrams: HashMap<u64, egui::Vec2>,
    diagram_pool: Option<DiagramPool>,
}

impl Drop for AssetCache {
    fn drop(&mut self) {
        // 断开任务通道，工作线程会自行退出
        self.pool = None;
        self.image_pool = None;
        self.diagram_pool = None;
    }
}

/// 超过 `max_side` 的图按比例缩到 `max_side`（保持宽高比），返回可上传的位图。
fn shrink_for_texture(bitmap: Bitmap, max_side: u32) -> Bitmap {
    let longest = bitmap.width.max(bitmap.height);
    if max_side == 0 || longest <= max_side {
        return bitmap;
    }
    // 先校验字节数与尺寸自洽，这样后面 `from_raw` 不会失败（失败就得把像素丢掉）
    let expected = bitmap.width as usize * bitmap.height as usize * 4;
    if bitmap.rgba.len() != expected {
        return bitmap;
    }
    let (width, height) = (bitmap.width, bitmap.height);
    let Bitmap { rgba, .. } = bitmap;
    let source = match image::RgbaImage::from_raw(width, height, rgba) {
        Some(source) => source,
        None => return Bitmap {
            width,
            height,
            rgba: Vec::new(),
            premultiplied: false,
            baseline: None,
        },
    };
    let scale = max_side as f32 / longest as f32;
    let new_width = ((width as f32 * scale).round() as u32).max(1);
    let new_height = ((height as f32 * scale).round() as u32).max(1);
    let resized = image::imageops::resize(
        &source,
        new_width,
        new_height,
        image::imageops::FilterType::Triangle,
    );
    Bitmap {
        width: new_width,
        height: new_height,
        rgba: resized.into_raw(),
        premultiplied: false,
        baseline: None,
    }
}

/// 长串（base64 图片）的廉价指纹：长度 + 头/中/尾各 128 字节。
fn fingerprint(text: &str) -> u64 {
    const SPAN: usize = 128;
    let mut hasher = DefaultHasher::new();
    text.len().hash(&mut hasher);
    let bytes = text.as_bytes();
    let head = &bytes[..bytes.len().min(SPAN)];
    head.hash(&mut hasher);
    if bytes.len() > SPAN * 2 {
        let mid = bytes.len() / 2;
        bytes[mid..(mid + SPAN).min(bytes.len())].hash(&mut hasher);
        bytes[bytes.len().saturating_sub(SPAN)..].hash(&mut hasher);
    }
    hasher.finish()
}

fn key(parts: &[&str]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for part in parts {
        part.hash(&mut hasher);
    }
    hasher.finish()
}

fn upload(ctx: &egui::Context, name: &str, bitmap: &Bitmap) -> egui::TextureHandle {
    let image = if bitmap.premultiplied {
        egui::ColorImage::from_rgba_premultiplied(
            [bitmap.width as usize, bitmap.height as usize],
            &bitmap.rgba,
        )
    } else {
        egui::ColorImage::from_rgba_unmultiplied(
            [bitmap.width as usize, bitmap.height as usize],
            &bitmap.rgba,
        )
    };
    ctx.load_texture(name, image, egui::TextureOptions::LINEAR)
}

fn loaded(ctx: &egui::Context, bitmap: &Bitmap) -> Loaded {
    let ppp = ctx.pixels_per_point().max(0.5);
    Loaded {
        texture: upload(ctx, "md-bitmap", bitmap),
        size: egui::vec2(bitmap.width as f32 / ppp, bitmap.height as f32 / ppp),
        baseline: bitmap.baseline.map(|baseline| baseline / ppp),
    }
}

/// 按上限淘汰最旧的条目。
fn trim<V>(map: &mut HashMap<u64, V>, order: &mut VecDeque<u64>, cap: usize) {
    while map.len() > cap {
        match order.pop_front() {
            Some(oldest) => {
                map.remove(&oldest);
            }
            None => break,
        }
    }
}

impl AssetCache {
    /// 把后台完成的结果（公式 / 图片 / 图表）收进来，返回本次完成的条数。
    ///
    /// 三个线程池各收各的——**不能**因为某个池还没创建就提前返回，
    /// 否则「只有图表在渲染、公式还没出现」时图表结果永远收不到（实测卡死 20 s 超时）。
    pub fn poll(&mut self, ctx: &egui::Context) -> usize {
        let mut done = 0;
        if let Some(pool) = self.pool.as_ref() {
            loop {
                match pool.results.try_recv() {
                    Ok((cache_key, result)) => {
                        self.pending.remove(&cache_key);
                        match result {
                            Ok(bitmap) => {
                                let loaded = loaded(ctx, &bitmap);
                                self.math.insert(cache_key, Entry::Ready(loaded));
                            }
                            Err(err) => {
                                self.math.insert(cache_key, Entry::Failed(err));
                            }
                        }
                        self.math_order.push_back(cache_key);
                        done += 1;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => break,
                }
            }
            if done > 0 {
                trim(&mut self.math, &mut self.math_order, MATH_CAP);
            }
        }
        // 图片解码结果
        let mut images_done = 0;
        if let Some(pool) = self.image_pool.as_ref() {
            loop {
                match pool.results.try_recv() {
                    Ok((cache_key, result)) => {
                        self.pending_images.remove(&cache_key);
                        match result {
                            Ok((bitmap, original)) => {
                                let ppp = ctx.pixels_per_point().max(0.5);
                                let loaded = Loaded {
                                    texture: upload(ctx, "md-image", &bitmap),
                                    size: egui::vec2(
                                        original.0 as f32 / ppp,
                                        original.1 as f32 / ppp,
                                    ),
                                    baseline: None,
                                };
                                self.images.insert(cache_key, Entry::Ready(loaded));
                            }
                            Err(err) => {
                                self.images.insert(cache_key, Entry::Failed(err));
                            }
                        }
                        self.image_order.push_back(cache_key);
                        images_done += 1;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => break,
                }
            }
        }
        if images_done > 0 {
            trim(&mut self.images, &mut self.image_order, IMAGE_CAP);
        }
        // 图表光栅化结果
        let mut diagrams_done = 0;
        if let Some(pool) = self.diagram_pool.as_ref() {
            loop {
                match pool.results.try_recv() {
                    Ok((cache_key, result)) => {
                        self.pending_diagrams.remove(&cache_key);
                        match result {
                            Ok(bitmap) => {
                                let loaded = loaded(ctx, &bitmap);
                                self.diagrams.insert(cache_key, Entry::Ready(loaded));
                            }
                            Err(err) => {
                                self.diagrams.insert(cache_key, Entry::Failed(err));
                            }
                        }
                        self.diagram_order.push_back(cache_key);
                        diagrams_done += 1;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => break,
                }
            }
        }
        if diagrams_done > 0 {
            trim(&mut self.diagrams, &mut self.diagram_order, DIAGRAM_CAP);
        }
        done + images_done + diagrams_done
    }

    /// 是否还有公式在后台渲染（自检截图要等它们落定）。
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
            || !self.pending_images.is_empty()
            || !self.pending_diagrams.is_empty()
    }

    /// 公式 → 纹理（**异步**）。
    ///
    /// `px_per_em` 传"物理像素"值（逻辑字号 × pixels_per_point）。
    /// 首次请求会在工作线程里光栅化，本帧返回 [`MathOutcome::Pending`]；
    /// 占位尺寸来自 KaTeX 的排版结果，所以尺寸精确、不会引起布局跳动。
    pub fn math_async(
        &mut self,
        ctx: &egui::Context,
        tex: &str,
        display: bool,
        px_per_em: f32,
        color: (u8, u8, u8),
    ) -> MathOutcome {
        let px = (px_per_em * 4.0).round() / 4.0; // 量化，避免字号微小变化导致缓存爆炸
        let cache_key = key(&[
            "math",
            tex,
            if display { "d" } else { "i" },
            &format!("{px:.2}"),
            &format!("{},{},{}", color.0, color.1, color.2),
        ]);
        match self.math.get(&cache_key) {
            Some(Entry::Ready(loaded)) => return MathOutcome::Ready(loaded.clone()),
            Some(Entry::Failed(err)) => return MathOutcome::Failed(err.clone()),
            None => {}
        }
        // 精确尺寸：只排版、不光栅化（很快），用来做占位
        let (width_em, ascent_em, depth_em) = md_core::mathimg::measure(tex, display)
            .unwrap_or((1.0, 0.8, 0.2));
        let size = egui::vec2(
            (width_em * px as f64) as f32,
            ((ascent_em + depth_em) * px as f64) as f32,
        );
        let ascent = (ascent_em * px as f64) as f32;

        if let Some(pending) = self.pending.get(&cache_key) {
            return MathOutcome::Pending {
                size: pending.0,
                ascent: pending.1,
            };
        }
        // 投递给工作线程（首次调用才起线程池）
        let pool = self.pool.get_or_insert_with(Pool::new);
        let job = (
            cache_key,
            tex.to_string(),
            display,
            px as f64,
            color,
        );
        if pool.jobs.send(job).is_err() {
            // 工作线程起不来：退回同步渲染，别让用户看不到公式
            return match md_core::mathimg::render(tex, display, px as f64, color) {
                Ok(bitmap) => {
                    let ready = loaded(ctx, &bitmap);
                    self.math.insert(cache_key, Entry::Ready(ready.clone()));
                    MathOutcome::Ready(ready)
                }
                Err(err) => MathOutcome::Failed(err),
            };
        }
        self.pending.insert(cache_key, (size, ascent));
        MathOutcome::Pending { size, ascent }
    }

    /// 图表 → 纹理 / 占位（**极坐标图异步**）。
    ///
    /// 只有**图表**（`xychart` / `chart` / `@startchart`）走异步：排版 + 生成 SVG 只要
    /// 0.1–0.3 ms，而 resvg 光栅化要 6–7 ms（@2x），放 UI 线程就是一次掉帧。占位尺寸来自
    /// **同步**跑完的排版结果（我们的内核直接给布局宽高，PlantUML 的图表从 SVG 头读），
    /// 所以是精确值，结果回来不改块高。流程图/时序图仍同步（它们没有尺寸先验，异步会引起跳动）。
    pub fn diagram_async(
        &mut self,
        ctx: &egui::Context,
        kind: DiagramKind,
        source: &str,
        scale: f32,
    ) -> DiagramOutcome {
        let scale_q = (scale * 4.0).round() / 4.0;
        let cache_key = key(&["diagram", kind.as_str(), source, &format!("{scale_q:.2}")]);
        match self.diagrams.get(&cache_key) {
            Some(Entry::Ready(loaded)) => return DiagramOutcome::Ready(loaded.clone()),
            Some(Entry::Failed(err)) => return DiagramOutcome::Failed(err.clone()),
            None => {}
        }
        // 图表一律异步（两种引擎都算得出精确尺寸）；其余图表种类同步
        let is_chart = kind == DiagramKind::Chart || md_core::diagram::is_plantuml_chart(source);
        if is_chart {
            if let Some(size) = self.pending_diagrams.get(&cache_key) {
                return DiagramOutcome::Pending { size: *size };
            }
            // 同步排版拿到精确尺寸 + SVG（0.1–0.3 ms），再把它交给工作线程光栅化
            match md_core::diagram::render_svg_sized(
                kind,
                source,
                &md_core::theme::Theme::default(),
            ) {
                Ok((svg, w, h)) => {
                    // `loaded()` 里 size = 位图宽 / ppp，而位图按 scale=ppp 光栅化，
                    // 所以返回后正好等于排版的逻辑宽高 —— 占位尺寸与最终完全一致
                    let size = egui::vec2(w, h);
                    let pool = self.diagram_pool.get_or_insert_with(DiagramPool::new);
                    if pool.jobs.send((cache_key, svg.clone(), scale_q)).is_ok() {
                        self.pending_diagrams.insert(cache_key, size);
                        return DiagramOutcome::Pending { size };
                    }
                    // 线程池投不进去：退回同步，别让用户看不到图
                    return match md_core::diagram::rasterize_svg(&svg, scale_q) {
                        Ok(bitmap) => {
                            let loaded = loaded(ctx, &bitmap);
                            self.diagrams.insert(cache_key, Entry::Ready(loaded.clone()));
                            self.diagram_order.push_back(cache_key);
                            trim(&mut self.diagrams, &mut self.diagram_order, DIAGRAM_CAP);
                            DiagramOutcome::Ready(loaded)
                        }
                        Err(err) => DiagramOutcome::Failed(err),
                    };
                }
                Err(err) => {
                    self.diagrams.insert(cache_key, Entry::Failed(err.clone()));
                    self.diagram_order.push_back(cache_key);
                    trim(&mut self.diagrams, &mut self.diagram_order, DIAGRAM_CAP);
                    return DiagramOutcome::Failed(err);
                }
            }
        }
        match md_core::diagram::render_bitmap(kind, source, scale_q) {
            Ok(bitmap) => {
                let loaded = loaded(ctx, &bitmap);
                self.diagrams.insert(cache_key, Entry::Ready(loaded.clone()));
                self.diagram_order.push_back(cache_key);
                trim(&mut self.diagrams, &mut self.diagram_order, DIAGRAM_CAP);
                DiagramOutcome::Ready(loaded)
            }
            Err(err) => {
                self.diagrams.insert(cache_key, Entry::Failed(err.clone()));
                self.diagram_order.push_back(cache_key);
                trim(&mut self.diagrams, &mut self.diagram_order, DIAGRAM_CAP);
                DiagramOutcome::Failed(err)
            }
        }
    }

    /// 本地图片文件 → 纹理（网络图片不加载，只提示）。
    /// `data:` URI 里的内嵌图片 → 纹理（**异步**）。
    ///
    /// 尺寸来自图片头（只解 base64 + 读 IHDR，很快），所以占位是精确的；完整解码在
    /// 工作线程做——一张 base64 图片完整解码要几十毫秒，放 UI 线程会让滚动一顿一顿。
    /// 取代码块的高亮结果（按内容 + 语言缓存）。
    ///
    /// 以前每帧都对每个代码块重跑一遍 syntect（`HighlightLines` 每次新建），
    /// 一屏 33 个代码块就是 1 ms 量级的白烧。
    pub fn code_spans(
        &mut self,
        code: &str,
        lang: Option<&str>,
    ) -> std::sync::Arc<Vec<Vec<md_core::highlight::Span>>> {
        let cache_key = key(&[code, lang.unwrap_or("")]);
        if let Some(spans) = self.code.get(&cache_key) {
            return std::sync::Arc::clone(spans);
        }
        let spans = std::sync::Arc::new(md_core::highlight::highlight(code, lang));
        self.code.insert(cache_key, std::sync::Arc::clone(&spans));
        self.code_order.push_back(cache_key);
        trim(&mut self.code, &mut self.code_order, CODE_CAP);
        spans
    }

    pub fn image_uri(&mut self, ctx: &egui::Context, uri: &str) -> ImageOutcome {
        // 长 base64 串每帧做哈希太贵：用"长度 + 头/中/尾各 128 字节"做指纹
        let cache_key = fingerprint(uri);
        match self.images.get(&cache_key) {
            Some(Entry::Ready(loaded)) => return ImageOutcome::Ready(loaded.clone()),
            Some(Entry::Failed(err)) => return ImageOutcome::Failed(err.clone()),
            None => {}
        }
        if let Some(size) = self.pending_images.get(&cache_key) {
            return ImageOutcome::Pending { size: *size };
        }
        let probed = match md_core::image::probe_data_uri(uri) {
            Ok(probed) => probed,
            Err(err) => {
                self.images.insert(cache_key, Entry::Failed(err.clone()));
                self.image_order.push_back(cache_key);
                trim(&mut self.images, &mut self.image_order, IMAGE_CAP);
                return ImageOutcome::Failed(err);
            }
        };
        let ppp = ctx.pixels_per_point().max(0.5);
        let size = egui::vec2(probed.width as f32 / ppp, probed.height as f32 / ppp);
        if self.image_pool.is_none() {
            self.image_pool = Some(ImagePool::new());
        }
        if let Some(pool) = self.image_pool.as_ref() {
            if pool.jobs.send((cache_key, probed.bytes, IMAGE_MAX_SIDE)).is_err() {
                self.image_pool = None;
            } else {
                self.pending_images.insert(cache_key, size);
            }
        }
        ImageOutcome::Pending { size }
    }

    pub fn image_file(&mut self, ctx: &egui::Context, path: &Path) -> Result<Loaded, String> {
        let cache_key = key(&["image", &path.to_string_lossy()]);
        match self.images.get(&cache_key) {
            Some(Entry::Ready(loaded)) => return Ok(loaded.clone()),
            Some(Entry::Failed(err)) => return Err(err.clone()),
            None => {}
        }
        let result = (|| -> Result<Loaded, String> {
            let bytes = std::fs::read(path)
                .map_err(|err| format!("读取图片失败 {}：{err}", path.display()))?;
            let decoded = image::load_from_memory(&bytes)
                .map_err(|err| format!("解码图片失败 {}：{err}", path.display()))?
                .to_rgba8();
            let (width, height) = decoded.dimensions();
            let bitmap = Bitmap {
                width,
                height,
                rgba: decoded.into_raw(),
                premultiplied: false,
                baseline: None,
            };
            Ok(loaded(ctx, &bitmap))
        })();
        match &result {
            Ok(loaded) => {
                self.images
                    .insert(cache_key, Entry::Ready(loaded.clone()));
            }
            Err(err) => {
                self.images
                    .insert(cache_key, Entry::Failed(err.clone()));
            }
        }
        self.image_order.push_back(cache_key);
        trim(&mut self.images, &mut self.image_order, IMAGE_CAP);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn math_is_rendered_off_thread_then_cached() {
        let ctx = egui::Context::default();
        let mut cache = AssetCache::default();

        // 首帧必须是占位（同步渲染会挡住 UI 线程，正是要避免的）
        let first = cache.math_async(&ctx, "x^2+y^2", false, 16.0, (0, 0, 0));
        assert!(
            matches!(first, MathOutcome::Pending { .. }),
            "首次请求应当立即返回占位，而不是等渲染"
        );
        let pending_size = match first {
            MathOutcome::Pending { size, .. } => size,
            _ => unreachable!(),
        };
        assert!(pending_size.x > 0.0 && pending_size.y > 0.0, "占位尺寸要真实");

        // 等后台线程把结果送回来
        let deadline = Instant::now() + Duration::from_secs(20);
        while cache.has_pending() {
            cache.poll(&ctx);
            if !cache.has_pending() {
                break;
            }
            assert!(Instant::now() < deadline, "后台渲染超时");
            std::thread::sleep(Duration::from_millis(10));
        }
        cache.poll(&ctx);

        // 结果落定后再请求，应当命中缓存直接拿到纹理
        let second = cache.math_async(&ctx, "x^2+y^2", false, 16.0, (0, 0, 0));
        match second {
            MathOutcome::Ready(loaded) => {
                assert!(loaded.size.x > 0.0 && loaded.size.y > 0.0);
                // 真图尺寸应当与占位尺寸接近（否则会出现布局跳动）
                assert!(
                    (loaded.size.y - pending_size.y).abs() <= 2.0,
                    "占位高度 {} 与真图高度 {} 差太多",
                    pending_size.y,
                    loaded.size.y
                );
            }
            _ => panic!("第二次请求应当命中缓存"),
        }
    }

    #[test]
    fn polar_chart_renders_off_thread_with_exact_placeholder() {
        let ctx = egui::Context::default();
        let mut cache = AssetCache::default();
        let source = "pie \"空气\" [氮: 78, 氧: 21, 氩: 1] labels percent\n";
        let first = cache.diagram_async(&ctx, DiagramKind::Chart, source, 1.0);
        let pending_size = match first {
            DiagramOutcome::Pending { size } => size,
            DiagramOutcome::Ready(_) => panic!("极坐标图应走异步（先返回占位）"),
            DiagramOutcome::Failed(err) => panic!("不应失败：{err}"),
        };
        assert!(pending_size.x > 100.0 && pending_size.y > 100.0, "占位尺寸要真实");

        let deadline = Instant::now() + Duration::from_secs(20);
        while cache.has_pending() {
            cache.poll(&ctx);
            if !cache.has_pending() {
                break;
            }
            assert!(Instant::now() < deadline, "图表后台光栅化超时");
            std::thread::sleep(Duration::from_millis(10));
        }
        cache.poll(&ctx);

        match cache.diagram_async(&ctx, DiagramKind::Chart, source, 1.0) {
            DiagramOutcome::Ready(loaded) => {
                // 占位与真图必须同尺寸，否则图出来会把下面的内容顶走
                assert!(
                    (loaded.size.x - pending_size.x).abs() < 0.6
                        && (loaded.size.y - pending_size.y).abs() < 0.6,
                    "占位 {:?} 与真图 {:?} 不一致",
                    pending_size,
                    loaded.size
                );
            }
            other => panic!(
                "第二次请求应命中缓存，实际 {}",
                match other {
                    DiagramOutcome::Pending { .. } => "仍在渲染",
                    DiagramOutcome::Failed(_) => "失败",
                    DiagramOutcome::Ready(_) => "就绪",
                }
            ),
        }
    }

    #[test]
    fn chart_diagrams_are_async_in_both_engines() {
        // Mermaid 方言（我们的内核）与 PlantUML 方言（plantuml-core）都是图表 → 都异步，
        // 且都能给出精确占位尺寸
        for (kind, source) in [
            (
                DiagramKind::Chart,
                "xychart\nx-axis [A, B]\ny-axis 0 --> 10\nbar \"s\" [3, 7]\n",
            ),
            (
                DiagramKind::Chart,
                "pie \"组成\" [A: 1, B: 2]\n",
            ),
            (
                DiagramKind::Plantuml,
                "@startchart\nh-axis [A, B]\nv-axis 0 --> 10\nbar [1, 2]\n@endchart\n",
            ),
        ] {
            let ctx = egui::Context::default();
            let mut cache = AssetCache::default();
            match cache.diagram_async(&ctx, kind, source, 1.0) {
                DiagramOutcome::Pending { size } => {
                    assert!(size.x > 100.0 && size.y > 80.0, "占位尺寸应真实：{size:?}");
                    assert!(cache.has_pending(), "应排进后台队列");
                }
                DiagramOutcome::Ready(_) => panic!("图表应走异步：{source}"),
                DiagramOutcome::Failed(err) => panic!("不应失败：{err}（{source}）"),
            }
        }
    }

    #[test]
    fn flowcharts_stay_synchronous() {
        let ctx = egui::Context::default();
        let mut cache = AssetCache::default();
        // 非图表（流程图）没有尺寸先验，保持同步
        match cache.diagram_async(&ctx, DiagramKind::Mermaid, "flowchart TD\nA --> B\n", 1.0) {
            DiagramOutcome::Ready(loaded) => assert!(loaded.size.x > 20.0),
            _ => panic!("流程图应同步返回"),
        }
        assert!(!cache.has_pending());
    }

    #[test]
    fn broken_formula_reports_error_instead_of_hanging() {
        let ctx = egui::Context::default();
        let mut cache = AssetCache::default();
        let _ = cache.math_async(&ctx, "\\frac{", true, 16.0, (0, 0, 0));
        let deadline = Instant::now() + Duration::from_secs(20);
        while cache.has_pending() {
            cache.poll(&ctx);
            assert!(Instant::now() < deadline, "错误公式不应卡在渲染中");
            std::thread::sleep(Duration::from_millis(10));
        }
        cache.poll(&ctx);
        assert!(
            matches!(
                cache.math_async(&ctx, "\\frac{", true, 16.0, (0, 0, 0)),
                MathOutcome::Failed(_)
            ),
            "语法错误的公式应当被记为失败"
        );
    }

    #[test]
    fn shrink_keeps_aspect_ratio() {
        let bitmap = Bitmap {
            width: 3000,
            height: 1000,
            rgba: vec![0; 3000 * 1000 * 4],
            premultiplied: false,
            baseline: None,
        };
        let shrunk = super::shrink_for_texture(bitmap, 2048);
        assert_eq!(shrunk.width, 2048);
        assert_eq!(shrunk.height, 683); // 1000 * 2048/3000 = 682.67 → 683
        assert_eq!(shrunk.rgba.len(), 2048 * 683 * 4);
    }

    #[test]
    fn shrink_leaves_small_images_alone() {
        let bitmap = Bitmap {
            width: 100,
            height: 50,
            rgba: vec![0; 100 * 50 * 4],
            premultiplied: false,
            baseline: None,
        };
        let shrunk = super::shrink_for_texture(bitmap, 2048);
        assert_eq!((shrunk.width, shrunk.height), (100, 50));
    }
}
