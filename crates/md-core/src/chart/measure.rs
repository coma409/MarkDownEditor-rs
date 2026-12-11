//! 文本宽度测量：与光栅化用同一套字体库，避免「量出来 40px、画出来 60px」。
//!
//! Mermaid 的做法是「先测量再分配空间」（`layout.ts` 顶部注释：measure first），旧版 v12
//! 则是按字符数 × 0.7em 估算——中文标签会明显偏窄导致被裁。我们手里已经有 `usvg::fontdb`
//! （`usvg` 的重导出）与 `rustybuzz`（resvg 的文本排版就是用它），直接用真实字形步进：
//! 选字规则与 `resvg` 光栅化时**完全一致**（同一个字体库、同一份族名列表），所以布局与
//! 最终像素是同源的。
//!
//! # 为什么要绕这一圈缓存字体
//!
//! `rustybuzz::Face::from_slice` 会把字体表解析一遍（微软雅黑 19 MB）：单次要 ~1.3 ms。
//! 一张 4 序列的柱状图有 30 个不同标签，逐次解析就是 39 ms——实测布局比光栅化还慢 6 倍。
//! 所以这里把字体字节放进进程级 `OnceLock`（拿到 `&'static [u8]`），再把解析好的
//! `Face<'static>` 缓存在**线程局部**（`Face` 不是 `Sync`，而渲染线程与 UI 线程各要一份）。

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use resvg::usvg;

/// SVG 里写死的族名列表：测量与渲染共用，改一处即可。
pub const FONT_FAMILY_CSS: &str = "Microsoft YaHei,Segoe UI,Arial,sans-serif";

/// 首选族名（按顺序回退）。Windows 一定有 Microsoft YaHei，中英文都能覆盖。
const PREFERRED: [&str; 2] = ["Microsoft YaHei", "Segoe UI"];

thread_local! {
    /// 当前线程已解析好的字体（字体 ID + 字节 + 解析结果）。
    static FACE: RefCell<Option<(usvg::fontdb::ID, rustybuzz::Face<'static>)>> =
        const { RefCell::new(None) };
}

/// 进程级缓存：选中的字体 ID 与其字节（只拷一次）。
///
/// `OnceLock<Box<[u8]>>` 能给出一份 `&'static [u8]`，于是 `Face<'static>` 的生命周期
/// 有着落，不需要 `unsafe`。
static FONT_BYTES: OnceLock<Option<(usvg::fontdb::ID, Box<[u8]>, u32)>> = OnceLock::new();

/// 文本测量器。测量结果按（字号，文本）缓存——同一张图的刻度标签会重复问很多次。
pub struct Measurer {
    db: Arc<usvg::fontdb::Database>,
    face: Option<usvg::fontdb::ID>,
    cache: RefCell<HashMap<(u32, String), f32>>,
}

impl Measurer {
    pub fn new(db: Arc<usvg::fontdb::Database>) -> Self {
        let families = [
            usvg::fontdb::Family::Name(PREFERRED[0]),
            usvg::fontdb::Family::Name(PREFERRED[1]),
            usvg::fontdb::Family::SansSerif,
        ];
        let query = usvg::fontdb::Query {
            families: &families,
            weight: usvg::fontdb::Weight::NORMAL,
            stretch: usvg::fontdb::Stretch::Normal,
            style: usvg::fontdb::Style::Normal,
        };
        Self {
            face: db.query(&query),
            db,
            cache: RefCell::new(HashMap::new()),
        }
    }

    /// 文本在给定字号下的宽度（逻辑像素）。
    pub fn width(&self, text: &str, size: f32) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let key = (size.to_bits(), text.to_string());
        if let Some(found) = self.cache.borrow().get(&key) {
            return *found;
        }
        let measured = self.measure(text, size);
        self.cache.borrow_mut().insert(key, measured);
        measured
    }

    fn measure(&self, text: &str, size: f32) -> f32 {
        let Some(id) = self.face else {
            return approximate(text, size);
        };
        let advance = with_face(&self.db, id, |face| {
            let units_per_em = face.units_per_em();
            if units_per_em == 0 {
                return None;
            }
            let mut buffer = rustybuzz::UnicodeBuffer::new();
            buffer.push_str(text);
            let glyphs = rustybuzz::shape(face, &[], buffer);
            let total: i64 = glyphs
                .glyph_positions()
                .iter()
                .map(|position| position.x_advance as i64)
                .sum();
            Some(total as f32 / units_per_em as f32 * size)
        });
        match advance.flatten() {
            Some(width) if width > 0.0 && width.is_finite() => width,
            _ => approximate(text, size),
        }
    }
}

/// 在**已解析**的字体上执行一段计算；字体只解析一次，之后各线程各缓存一份。
fn with_face<R>(
    db: &usvg::fontdb::Database,
    id: usvg::fontdb::ID,
    run: impl FnOnce(&rustybuzz::Face<'_>) -> R,
) -> Option<R> {
    // 已经把字体字节搬进 OnceLock 了吗？没有就从 fontdb 拷一份（只拷一次）
    let entry: &'static Option<(usvg::fontdb::ID, Box<[u8]>, u32)> = FONT_BYTES.get_or_init(|| {
        db.with_face_data(id, |data, index| {
            (id, data.to_vec().into_boxed_slice(), index)
        })
    });
    let (cached_id, bytes, index) = entry.as_ref()?;
    if *cached_id != id {
        // 换了字体（极少见：系统装了两套同名族）：退回逐次解析，别为了缓存读错字体
        return db.with_face_data(id, |data, index| {
            let face = rustybuzz::Face::from_slice(data, index)?;
            Some(run(&face))
        })?;
    }
    // 先把 `&'static [u8]` 落成局部变量：`Face<'static>` 会被存进线程局部，
    // 闭包必须捕获 'static 的数据（捕获对局部变量的引用会「借用了更短的生命周期」）
    let slice: &'static [u8] = bytes;
    let face_index = *index;
    FACE.with(|slot| {
        let mut slot = slot.borrow_mut();
        let stale = !matches!(slot.as_ref(), Some((face_id, _)) if *face_id == id);
        if stale {
            *slot = rustybuzz::Face::from_slice(slice, face_index).map(|face| (id, face));
        }
        let (_, face) = slot.as_ref()?;
        Some(run(face))
    })
}

/// 兜底估算：ASCII 按 0.55em、其余（中日韩等）按 1em。
fn approximate(text: &str, size: f32) -> f32 {
    let ems: f32 = text
        .chars()
        .map(|ch| if ch.is_ascii() { 0.55 } else { 1.0 })
        .sum();
    ems * size
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measurer() -> Option<Measurer> {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        if db.is_empty() {
            return None;
        }
        Some(Measurer::new(Arc::new(db)))
    }

    #[test]
    fn measures_wider_text_as_wider() {
        let Some(m) = measurer() else {
            return; // 无系统字体的环境跳过
        };
        let narrow = m.width("i", 12.0);
        let wide = m.width("MMMM", 12.0);
        assert!(wide > narrow * 2.0, "narrow={narrow} wide={wide}");
        assert!(m.width("", 12.0) == 0.0);
    }

    #[test]
    fn larger_size_measures_wider() {
        let Some(m) = measurer() else { return };
        let small = m.width("刻度 123", 10.0);
        let large = m.width("刻度 123", 20.0);
        assert!(large > small * 1.8 && large < small * 2.2, "small={small} large={large}");
    }

    #[test]
    fn fallback_approximation_is_finite() {
        assert!(approximate("abc中文", 12.0) > 0.0);
        assert_eq!(approximate("", 12.0), 0.0);
    }

    #[test]
    fn repeated_measurement_is_cached_and_fast() {
        let Some(m) = measurer() else { return };
        // 40 个不同文本：首轮会把字体解析一次，之后同进程内应当远快于「每次解析」
        let texts: Vec<String> = (0..40).map(|index| format!("标签{index} 12.5")).collect();
        let start = std::time::Instant::now();
        for text in &texts {
            let _ = m.width(text, 12.0);
        }
        let first = start.elapsed();
        let start = std::time::Instant::now();
        for _ in 0..10 {
            for text in &texts {
                let _ = m.width(text, 12.0);
            }
        }
        let cached = start.elapsed();
        // 400 次命中缓存必须比 40 次含解析更便宜（解析 19 MB 字体 ≥ 数毫秒）
        assert!(
            cached < first * 4,
            "命中缓存应极快：首轮 {first:?} vs 400 次 {cached:?}"
        );
    }
}
