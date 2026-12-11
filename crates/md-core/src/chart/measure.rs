//! 文本宽度测量：与光栅化用同一套字体库，避免「量出来 40px、画出来 60px」。
//!
//! Mermaid 的做法是「先测量再分配空间」（`layout.ts` 顶部注释：measure first），旧版 v12
//! 则是按字符数 × 0.7em 估算——中文标签会明显偏窄导致被裁。我们手里已经有 `usvg::fontdb`
//! （`usvg` 的重导出）与 `rustybuzz`（resvg 的文本排版就是用它），直接用真实字形步进：
//! 选字规则与 `resvg` 光栅化时**完全一致**（同一个字体库、同一份族名列表），所以布局与
//! 最终像素是同源的。

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use resvg::usvg;

/// SVG 里写死的族名列表：测量与渲染共用，改一处即可。
pub const FONT_FAMILY_CSS: &str = "Microsoft YaHei,Segoe UI,Arial,sans-serif";

/// 首选族名（按顺序回退）。Windows 一定有 Microsoft YaHei，中英文都能覆盖。
const PREFERRED: [&str; 2] = ["Microsoft YaHei", "Segoe UI"];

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
        let advance = self.db.with_face_data(id, |data, index| {
            let face = rustybuzz::Face::from_slice(data, index)?;
            let units_per_em = face.units_per_em();
            if units_per_em == 0 {
                return None;
            }
            let mut buffer = rustybuzz::UnicodeBuffer::new();
            buffer.push_str(text);
            let glyphs = rustybuzz::shape(&face, &[], buffer);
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
}
