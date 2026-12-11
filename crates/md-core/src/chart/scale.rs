//! 比例尺：d3 `scaleLinear` / `scaleBand` 的移植（对应 Mermaid 的 `layout/scale.ts`）。
//!
//! 只有两种映射，够 XY 图表用：数值轴线性映射，类目轴等距取中心。

/// d3 `scaleLinear().domain(d).range(r)`：两点线性映射。
///
/// 域给反了（`d1 < d0`）会连同值域一起翻转，这与 d3 的处理一致；域退化成一点时
/// 一律映射到值域中点（d3 `normalize` 的约定），避免除零产出 NaN。
pub fn linear(domain: (f64, f64), range: (f64, f64)) -> impl Fn(f64) -> f64 + Copy {
    let (mut d0, mut d1) = domain;
    let (mut r0, mut r1) = range;
    if d1 < d0 {
        std::mem::swap(&mut d0, &mut d1);
        std::mem::swap(&mut r0, &mut r1);
    }
    let span = d1 - d0;
    move |value: f64| {
        let k = if span == 0.0 { 0.5 } else { (value - d0) / span };
        r0 * (1.0 - k) + r1 * k
    }
}

/// d3 `scaleBand`（`paddingInner(1)` / `paddingOuter(0)` / `align(0.5)`）：类目中心位置。
///
/// 首尾类目正好落在值域两端，只有一条类目时居中。
pub fn band_centers(count: usize, range: (f64, f64)) -> Vec<f64> {
    let (r0, r1) = range;
    if count == 0 {
        return Vec::new();
    }
    if count == 1 {
        return vec![(r0 + r1) * 0.5];
    }
    let step = (r1 - r0) / (count - 1) as f64;
    (0..count).map(|index| r0 + step * index as f64).collect()
}

/// 类目槽位宽度（用于柱宽）：整段宽度按类目数均分。
pub fn band_slot(count: usize, range: (f64, f64)) -> f64 {
    if count == 0 {
        return 0.0;
    }
    ((range.1 - range.0) / count as f64).abs()
}

/// 柱状图用的类目中心：每个类目占一格，中心落在格子正中。
///
/// 与 [`band_centers`]（d3 `scaleBand` 的点状映射，首尾贴在值域两端）不同——那样第一根
/// 柱子会有一半探出坐标轴。柱图取「格内居中」才是常规画法，实测也才不出界。
pub fn band_centers_inset(count: usize, range: (f64, f64)) -> Vec<f64> {
    if count == 0 {
        return Vec::new();
    }
    let (r0, r1) = range;
    let slot = (r1 - r0) / count as f64;
    (0..count)
        .map(|index| r0 + slot * (index as f64 + 0.5))
        .collect()
}

// ── f32 版本：布局里的长度都是 f32，这里做一层薄封装，免得调用处到处写 `as f64` ──────

/// [`linear`] 的 f32 版本：数据域仍是 f64（数据是数值），值域是像素 f32。
pub fn linear_px(domain: (f64, f64), range: (f32, f32)) -> impl Fn(f64) -> f32 + Copy {
    let inner = linear(domain, (range.0 as f64, range.1 as f64));
    move |value: f64| inner(value) as f32
}

/// [`band_centers`] 的 f32 版本。
pub fn band_centers_px(count: usize, range: (f32, f32)) -> Vec<f32> {
    band_centers(count, (range.0 as f64, range.1 as f64))
        .into_iter()
        .map(|value| value as f32)
        .collect()
}

/// [`band_centers_inset`] 的 f32 版本。
pub fn band_centers_inset_px(count: usize, range: (f32, f32)) -> Vec<f32> {
    band_centers_inset(count, (range.0 as f64, range.1 as f64))
        .into_iter()
        .map(|value| value as f32)
        .collect()
}

/// [`band_slot`] 的 f32 版本。
pub fn band_slot_px(count: usize, range: (f32, f32)) -> f32 {
    band_slot(count, (range.0 as f64, range.1 as f64)) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_maps_ends_exactly() {
        let scale = linear((0.0, 100.0), (10.0, 410.0));
        assert_eq!(scale(0.0), 10.0);
        assert_eq!(scale(100.0), 410.0);
        assert_eq!(scale(50.0), 210.0);
    }

    #[test]
    fn linear_flips_reversed_domain() {
        let scale = linear((10.0, 0.0), (0.0, 100.0));
        assert_eq!(scale(0.0), 100.0);
        assert_eq!(scale(5.0), 50.0);
    }

    #[test]
    fn linear_survives_empty_domain() {
        let scale = linear((5.0, 5.0), (0.0, 100.0));
        assert_eq!(scale(5.0), 50.0);
        assert!(scale(5.0).is_finite());
    }

    #[test]
    fn band_centers_span_the_range() {
        let centers = band_centers(4, (0.0, 300.0));
        assert_eq!(centers, vec![0.0, 100.0, 200.0, 300.0]);
        assert_eq!(band_centers(1, (0.0, 100.0)), vec![50.0]);
        assert!(band_centers(0, (0.0, 100.0)).is_empty());
        assert_eq!(band_slot(4, (0.0, 300.0)), 75.0);
    }

    #[test]
    fn inset_centers_sit_inside_each_slot() {
        let centers = band_centers_inset(4, (0.0, 300.0));
        assert_eq!(centers, vec![37.5, 112.5, 187.5, 262.5]);
        // 每个中心到边界至少半个槽宽，柱子才不会出界
        assert!(centers[0] - 0.0 >= 37.5 - 1e-9);
        assert!(300.0 - centers[3] >= 37.5 - 1e-9);
        assert!(band_centers_inset(0, (0.0, 100.0)).is_empty());
    }
}
