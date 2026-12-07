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

/// 一个公式渲染任务。
type MathJob = (u64, String, bool, f64, (u8, u8, u8));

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

#[derive(Default)]
pub struct AssetCache {
    math: HashMap<u64, Entry>,
    diagrams: HashMap<u64, Entry>,
    images: HashMap<u64, Entry>,
    /// 插入顺序，供淘汰使用
    math_order: VecDeque<u64>,
    diagram_order: VecDeque<u64>,
    image_order: VecDeque<u64>,
    /// 正在后台渲染的公式：key → 精确占位尺寸
    pending: HashMap<u64, (egui::Vec2, f32)>,
    pool: Option<Pool>,
}

impl Drop for AssetCache {
    fn drop(&mut self) {
        // 断开任务通道，工作线程会自行退出
        self.pool = None;
    }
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
    /// 把后台完成的公式结果收进来，返回本次完成的条数。
    pub fn poll(&mut self, ctx: &egui::Context) -> usize {
        let Some(pool) = self.pool.as_ref() else {
            return 0;
        };
        let mut done = 0;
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
        done
    }

    /// 是否还有公式在后台渲染（自检截图要等它们落定）。
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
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

    /// 图表 → 纹理。`scale` 传 `pixels_per_point`，保证屏幕上是清晰的。
    pub fn diagram(
        &mut self,
        ctx: &egui::Context,
        kind: DiagramKind,
        source: &str,
        scale: f32,
    ) -> Result<Loaded, String> {
        let scale_q = (scale * 4.0).round() / 4.0;
        let cache_key = key(&["diagram", kind.as_str(), source, &format!("{scale_q:.2}")]);
        match self.diagrams.get(&cache_key) {
            Some(Entry::Ready(loaded)) => return Ok(loaded.clone()),
            Some(Entry::Failed(err)) => return Err(err.clone()),
            None => {}
        }
        match md_core::diagram::render_bitmap(kind, source, scale_q) {
            Ok(bitmap) => {
                let loaded = loaded(ctx, &bitmap);
                self.diagrams.insert(cache_key, Entry::Ready(loaded.clone()));
                self.diagram_order.push_back(cache_key);
                trim(&mut self.diagrams, &mut self.diagram_order, DIAGRAM_CAP);
                Ok(loaded)
            }
            Err(err) => {
                self.diagrams.insert(cache_key, Entry::Failed(err.clone()));
                self.diagram_order.push_back(cache_key);
                trim(&mut self.diagrams, &mut self.diagram_order, DIAGRAM_CAP);
                Err(err)
            }
        }
    }

    /// 本地图片文件 → 纹理（网络图片不加载，只提示）。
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
}
