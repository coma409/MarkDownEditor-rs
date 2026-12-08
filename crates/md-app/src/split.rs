//! 左右分栏的宽度策略：**默认 1:1，窗口缩放时按比例跟随**。
//!
//! 对齐 VNote 的实际做法（2026-12-08 查阅其 master 源码）：
//!
//! * **1:1 的默认值**来自 `WidgetUtils::distributeWidgetsOfSplitter()`
//!   （`src/gui/utils/widgetutils.cpp`）——它把总宽除以面板数逐个 `setSizes()`，
//!   即“显式设成等宽”。VNote 并没有给分隔器设 stretch factor。
//! * **缩放窗口时保持比例**来自 Qt `QSplitter` 的默认行为：未设置 stretch factor 时，
//!   `QSplitterPrivate::doResize()`（qtbase `src/widgets/widgets/qsplitter.cpp:493-500`）
//!   把**当前像素宽度当作 stretch 权重**，于是空间按现有比例分配。
//! * VNote 还会在编辑/阅读模式切换时保存并 `setSizes(m_splitter->sizes())` 还原，
//!   `setSizes` 会按比例归一化，所以用户的比例能跨模式保留。
//!
//! 我们没有 QSplitter，于是把“比例”本身当成唯一状态：效果等价于 Qt 的
//! “权重=当前宽度”，但不必每帧读像素宽度（也就不会因为 egui 的夹取而漂移）。
//!
//! egui 的 `Panel` 会把宽度持久化在 `PanelState` 里（像素值），窗口变大时它不会自己按比例走，
//! 所以这里每帧算一次目标宽度再写回去。
//!
//! **比例只在用户拖拽分隔条时更新**：窗口的四边/四角怎么拖都只是"同一个比例换了个总宽度"。

/// 单侧最小宽度（与面板的 `min_size` 保持一致）
pub const MIN_PANE: f32 = 240.0;

/// 允许的最小/最大比例，避免一侧被挤没
const MIN_RATIO: f32 = 0.15;
const MAX_RATIO: f32 = 0.85;

/// 左右分栏比例状态。
#[derive(Clone, Debug)]
pub struct SplitRatio {
    ratio: f32,
    /// 上一帧写进 `PanelState` 的宽度；`None` = 还没写过（首帧）
    applied: Option<f32>,
    /// 用户是否手动调整过（仅用于诊断/展示，逻辑上不依赖它）
    user_adjusted: bool,
}

impl Default for SplitRatio {
    fn default() -> Self {
        Self {
            ratio: 0.5,
            applied: None,
            user_adjusted: false,
        }
    }
}

impl SplitRatio {
    /// 当前比例（0.15 ~ 0.85）。
    pub fn ratio(&self) -> f32 {
        self.ratio
    }

    /// 用户是否手动调整过比例。
    pub fn user_adjusted(&self) -> bool {
        self.user_adjusted
    }

    /// 给定可用总宽度，算出左侧面板应有的宽度。
    pub fn width_for(&self, total_width: f32) -> f32 {
        let max = (total_width - MIN_PANE).max(MIN_PANE);
        (total_width * self.ratio).clamp(MIN_PANE, max)
    }

    /// 记录本帧要写入面板状态的宽度。
    pub fn mark_applied(&mut self, width: f32) {
        self.applied = Some(width);
    }

    /// 用户拖过分隔条后，采纳他定下的比例。
    ///
    /// **只有拖拽分隔条才允许改变比例**：拖动窗口的四边或四角一律不算
    /// （窗口缩放时宽度按比例重算，本身就不该产生新比例）。
    ///
    /// 早期版本靠"本帧读到的宽度 ≠ 上一帧写入的宽度"来推断用户操作，那会误判：
    /// 窗口窄于两侧最小宽度之和时，egui 会把面板宽度夹到窗口宽度，
    /// 于是"读到的宽度"和"写入的宽度"必然不等——窗口被拖窄一次，比例就永久跑偏。
    /// 现在改由调用方用分隔条的拖拽响应（`dragged()/drag_stopped()`）显式触发。
    pub fn adopt_user_width(&mut self, width: f32, total_width: f32) {
        if total_width <= 0.0 || width <= 0.0 {
            return;
        }
        let ratio = (width / total_width).clamp(MIN_RATIO, MAX_RATIO);
        if (ratio - self.ratio).abs() < 0.002 {
            return;
        }
        self.ratio = ratio;
        self.user_adjusted = true;
    }

    /// 回到默认 1:1（双击分隔条时调用）。
    pub fn reset(&mut self) {
        self.ratio = 0.5;
        self.user_adjusted = false;
        self.applied = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_half() {
        let split = SplitRatio::default();
        assert!((split.ratio() - 0.5).abs() < f32::EPSILON);
        assert!((split.width_for(1440.0) - 720.0).abs() < 0.01);
    }

    #[test]
    fn follows_window_resize_proportionally() {
        let split = SplitRatio::default();
        // 窗口从 1440 变到 1920、再缩到 1000，左侧都应保持一半
        assert!((split.width_for(1920.0) - 960.0).abs() < 0.01);
        assert!((split.width_for(1000.0) - 500.0).abs() < 0.01);
        // 极窄（窄于两倍最小宽度）时左侧固定为最小宽度，不清零、也不溢出窗口
        assert!((split.width_for(400.0) - MIN_PANE).abs() < 0.01);
        assert!(split.width_for(400.0) <= 400.0);
        assert!(split.width_for(300.0) <= 300.0);
    }

    #[test]
    fn manual_drag_becomes_the_new_ratio() {
        let mut split = SplitRatio::default();
        split.mark_applied(720.0);
        // 用户把分隔条拖到 900（总宽 1440）
        split.adopt_user_width(900.0, 1440.0);
        assert!((split.ratio() - 0.625).abs() < 0.001);
        assert!(split.user_adjusted());
        // 之后窗口变大，仍按 0.625 分配
        assert!((split.width_for(1920.0) - 1200.0).abs() < 0.01);
    }

    #[test]
    fn ignores_tiny_differences() {
        let mut split = SplitRatio::default();
        split.adopt_user_width(720.3, 1440.0);
        assert!((split.ratio() - 0.5).abs() < f32::EPSILON);
        assert!(!split.user_adjusted());
    }

    #[test]
    fn clamps_extreme_drag() {
        let mut split = SplitRatio::default();
        split.adopt_user_width(1439.0, 1440.0); // 拖到底
        assert!(split.ratio() <= MAX_RATIO + 1e-6);
        assert!(split.width_for(1440.0) <= 1440.0 - MIN_PANE + 0.01);
    }

    #[test]
    fn reset_returns_to_half() {
        let mut split = SplitRatio::default();
        split.adopt_user_width(300.0, 1440.0);
        assert!(split.user_adjusted());
        split.reset();
        assert!((split.ratio() - 0.5).abs() < f32::EPSILON);
        assert!(!split.user_adjusted());
        assert!(split.applied.is_none());
    }

    /// 回归：窗口被拖得比"两侧最小宽度之和"还窄时，egui 会夹住面板宽度。
    /// 这属于窗口缩放，不能当成用户改了比例——否则窗口拖窄一次，1:1 就永久变成 85:15。
    #[test]
    fn narrow_window_does_not_change_ratio() {
        let mut split = SplitRatio::default();
        // 模拟：窗口 1440 → 写入 720 → 用户把窗口拖窄到 200（宽度被 egui 夹到 200）
        for total in [1200.0, 800.0, 470.0, 300.0, 200.0] {
            let width = split.width_for(total);
            split.mark_applied(width);
            // 调用方只会在"分隔条被拖拽"时才调用 adopt，这里不调用即代表纯窗口缩放
            assert!((split.ratio() - 0.5).abs() < f32::EPSILON, "窗口宽度 {total} 时比例被改了");
        }
        // 再放大回去，仍然是 1:1
        assert!((split.width_for(1920.0) - 960.0).abs() < 0.01);
    }

    /// 回归：拖动窗口边缘/角（等价于 repeatedly 用新宽度算宽度）不应改动用户比例
    #[test]
    fn window_resize_keeps_user_ratio() {
        let mut split = SplitRatio::default();
        split.adopt_user_width(1000.0, 1440.0); // 用户拖到 69.4%
        let user = split.ratio();
        for total in [800.0, 1600.0, 2560.0, 640.0, 1440.0] {
            let width = split.width_for(total);
            split.mark_applied(width);
            assert!((split.ratio() - user).abs() < f32::EPSILON, "窗口 {total} 时用户比例被改");
            // 分栏宽度始终按用户比例分配（窄窗受最小宽度夹紧）
            let expected = (total * user).clamp(MIN_PANE, (total - MIN_PANE).max(MIN_PANE));
            assert!((width - expected).abs() < 0.01);
        }
    }
}
