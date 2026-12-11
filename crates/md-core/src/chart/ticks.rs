//! 刻度算法：d3-array `ticks()` / `nice()` 的移植。
//!
//! Mermaid 的 `layout/scale.ts` 就是这么做的（它把 d3 的三个函数抄了一遍），这里照同样的
//! 算式落地，保证「同一个 domain + count」得到与 d3 一致的刻度序列——否则同样的数据在
//! 浏览器预览里和我们的编辑器里刻度会不一样。
//!
//! 与 d3 的唯一差别在取整：JS 的 `Math.round` 对 .5 一律向 +∞ 取整（`(-0.5)` 得 `-0`），
//! Rust 的 `f64::round` 是远离零取整，所以统一走 [`js_round`]。

/// sqrt(50) / sqrt(10) / sqrt(2)：d3 判定步长因子的阈值
const E10: f64 = 7.071_067_811_865_475_5;
const E5: f64 = 3.162_277_660_168_379_5;
const E2: f64 = 1.414_213_562_373_095_1;

/// JS `Math.round`：半值向 +∞ 取整。
fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// 步长因子：1 / 2 / 5 / 10 里挑一个最贴近 `error` 的。
fn factor(error: f64) -> f64 {
    if error >= E10 {
        10.0
    } else if error >= E5 {
        5.0
    } else if error >= E2 {
        2.0
    } else {
        1.0
    }
}

/// d3 `tickIncrement(start, stop, count)`：刻度间距（负数表示按倒数计）。
pub fn tick_increment(start: f64, stop: f64, count: f64) -> f64 {
    let step = (stop - start) / count.max(0.0);
    if !step.is_finite() || step == 0.0 {
        return 0.0;
    }
    let power = step.log10().floor();
    let error = step / 10f64.powf(power);
    let factor = factor(error);
    if power >= 0.0 {
        factor * 10f64.powf(power)
    } else {
        -10f64.powf(-power) / factor
    }
}

/// d3 `tickSpec`：首尾索引与增量（增量为负时用 `k / -inc` 取值）。
fn tick_spec(start: f64, stop: f64, count: f64) -> (f64, f64, f64) {
    let step = (stop - start) / count.max(0.0);
    let power = step.log10().floor();
    let error = step / 10f64.powf(power);
    let factor = factor(error);
    if power < 0.0 {
        let inverse = 10f64.powf(-power) / factor;
        let mut first = js_round(start * inverse);
        let mut last = js_round(stop * inverse);
        if first / inverse < start {
            first += 1.0;
        }
        if last / inverse > stop {
            last -= 1.0;
        }
        (first, last, -inverse)
    } else {
        let increment = 10f64.powf(power) * factor;
        let mut first = js_round(start / increment);
        let mut last = js_round(stop / increment);
        if first * increment < start {
            first += 1.0;
        }
        if last * increment > stop {
            last -= 1.0;
        }
        (first, last, increment)
    }
}

/// d3 `ticks(start, stop, count)`：落在 `[start, stop]` 内的圆整刻度值。
pub fn ticks(start: f64, stop: f64, count: f64) -> Vec<f64> {
    if !(count > 0.0) || !start.is_finite() || !stop.is_finite() {
        return Vec::new();
    }
    if start == stop {
        return vec![start];
    }
    let reverse = stop < start;
    let (first, last, increment) = if reverse {
        tick_spec(stop, start, count)
    } else {
        tick_spec(start, stop, count)
    };
    if !(last >= first) {
        return Vec::new();
    }
    let total = (last - first + 1.0) as usize;
    let mut out = Vec::with_capacity(total);
    for index in 0..total {
        let k = if reverse {
            last - index as f64
        } else {
            first + index as f64
        };
        out.push(if increment < 0.0 {
            k / -increment
        } else {
            k * increment
        });
    }
    out
}

/// d3 `nice(domain, count)`：把范围扩到刻度上（沿用 d3 的循环收敛写法）。
pub fn nice(start: f64, stop: f64, count: f64) -> (f64, f64) {
    let (mut lo, mut hi) = (start, stop);
    // d3 靠「步长不再变化」终止；这里加一道迭代上限，防浮点让循环卡住
    let mut previous = f64::NAN;
    for _ in 0..32 {
        let step = tick_increment(lo, hi, count);
        if step == previous || step == 0.0 || !step.is_finite() {
            break;
        }
        previous = step;
        if step > 0.0 {
            lo = (lo / step).floor() * step;
            hi = (hi / step).ceil() * step;
        } else {
            lo = (lo * step).ceil() / step;
            hi = (hi * step).floor() / step;
        }
    }
    (lo, hi)
}

/// 数据范围 → 圆整后的轴范围。始终把 0 包进来（柱状图必须有零基准线），
/// 这个口径与 PlantUML `ChartAxis.withNiceRange` 一致。
pub fn nice_domain(data_min: f64, data_max: f64, count: f64) -> (f64, f64) {
    let lo = data_min.min(0.0);
    let hi = data_max.max(0.0);
    if !lo.is_finite() || !hi.is_finite() {
        return (0.0, 1.0);
    }
    if lo == hi {
        return (lo, lo + 1.0);
    }
    let (lo, hi) = nice(lo, hi, count);
    if hi <= lo {
        (lo, lo + 1.0)
    } else {
        (lo, hi)
    }
}

/// 刻度标签的文本形式：整数不带小数点，其余最多 3 位小数并去掉尾零。
pub fn format_tick(value: f64) -> String {
    if !value.is_finite() {
        return "—".to_string();
    }
    let rounded = (value * 1e6).round() / 1e6;
    if rounded == rounded.trunc() && rounded.abs() < 1e15 {
        return format!("{}", rounded as i64);
    }
    let text = format!("{rounded:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// 按显式间距生成刻度（PlantUML `spacing N`）。
pub fn ticks_with_spacing(min: f64, max: f64, step: f64) -> Vec<f64> {
    if !(step > 0.0) || !min.is_finite() || !max.is_finite() || max <= min {
        return Vec::new();
    }
    let first = (min / step).ceil() * step;
    let mut out = Vec::new();
    let mut value = first;
    // 上限 1000 个刻度：防止 spacing 写成 0.0001 时把内存吃光
    while value <= max + step * 1e-9 && out.len() < 1000 {
        out.push((value * 1e6).round() / 1e6);
        value += step;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_like_javascript() {
        assert_eq!(js_round(0.5), 1.0);
        assert_eq!(js_round(-0.5), 0.0);
        assert_eq!(js_round(-2.5), -2.0);
        assert_eq!(js_round(2.5), 3.0);
    }

    #[test]
    fn matches_d3_for_common_domains() {
        assert_eq!(ticks(0.0, 100.0, 5.0), vec![0.0, 20.0, 40.0, 60.0, 80.0, 100.0]);
        // 0..1 用 10 格：d3 给 0, 0.1, …, 1.0
        let unit = ticks(0.0, 1.0, 10.0);
        assert_eq!(unit.len(), 11);
        assert!((unit[1] - 0.1).abs() < 1e-12);
        assert!((unit[10] - 1.0).abs() < 1e-12);
        // 38 用 6 格：间距 5（d3 的经典结果，最大刻度 35 而不是硬凑到 38）
        assert_eq!(ticks(0.0, 38.0, 6.0), vec![0.0, 5.0, 10.0, 15.0, 20.0, 25.0, 30.0, 35.0]);
        // 负值轴
        assert_eq!(ticks(-10.0, 50.0, 6.0), vec![-10.0, 0.0, 10.0, 20.0, 30.0, 40.0, 50.0]);
    }

    #[test]
    fn handles_degenerate_input() {
        assert!(ticks(0.0, 0.0, 5.0) == vec![0.0]);
        assert!(ticks(0.0, 10.0, 0.0).is_empty());
        assert!(ticks(f64::NAN, 10.0, 5.0).is_empty());
    }

    #[test]
    fn nice_expands_to_round_bounds() {
        // d3 的 nice 以「步长不再变化」收敛：45..70 的步长是 10，所以上界停在 70
        assert_eq!(nice_domain(45.0, 70.0, 6.0), (0.0, 70.0));
        assert_eq!(nice_domain(0.0, 38.0, 6.0), (0.0, 40.0));
        assert_eq!(nice_domain(-20.0, 70.0, 6.0), (-20.0, 80.0));
        // 零数据也要能画
        assert_eq!(nice_domain(0.0, 0.0, 6.0), (0.0, 1.0));
    }

    #[test]
    fn formats_tick_labels() {
        assert_eq!(format_tick(100.0), "100");
        assert_eq!(format_tick(-0.0), "0");
        assert_eq!(format_tick(0.5), "0.5");
        assert_eq!(format_tick(1.234567), "1.235");
        assert_eq!(format_tick(1e9), "1000000000");
    }

    #[test]
    fn spacing_generates_even_ticks() {
        assert_eq!(ticks_with_spacing(-10.0, 50.0, 10.0), vec![-10.0, 0.0, 10.0, 20.0, 30.0, 40.0, 50.0]);
        assert_eq!(ticks_with_spacing(0.0, 100.0, 25.0), vec![0.0, 25.0, 50.0, 75.0, 100.0]);
        assert!(ticks_with_spacing(0.0, 100.0, 0.0).is_empty());
    }
}
