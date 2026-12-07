//! 左右分栏的宽度策略：**默认 1:1，窗口缩放时按比例跟随**。
//!
//! 参考 VNote（Qt `QSplitter` 的 `setStretchFactor`）：两侧共享一个“比例”，
//! 窗口变宽变窄时按比例分配，而不是各自保持像素宽度。用户拖动分隔条后，
//! 新的比例就是用户的意愿，之后缩放窗口仍按那个比例走。
//!
//! egui 的 `Panel` 会把宽度持久化在 `PanelState` 里（像素值），窗口变大时它不会自己按比例走，
//! 所以这里每帧算一次目标宽度再写回去；同时通过“上一帧写入值 vs 本帧读到的持久值”判断
//! 用户是否动过分隔条。

/// 单侧最小宽度（与面板的 `min_size` 保持一致）
pub const MIN_PANE: f32 = 240.0;

/// 允许的最小/最大比例，避免一侧被挤没
const MIN_RATIO: f32 = 0.15;
const MAX_RATIO: f32 = 0.85;

/// 认为“用户改过宽度”的最小像素差（小于它的抖动是取整误差）
const EPSILON: f32 = 0.5;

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

    /// 根据本帧从 `PanelState` 读到的宽度，判断用户是否手动调过分隔条。
    ///
    /// * `persisted` —— 本帧从面板状态读到的宽度（首帧为 `None`）
    /// * `total_width` —— 可用总宽度
    ///
    /// 只有“读到的宽度与本程序上一帧写入的宽度不一致”才说明是外部行为改的
    /// （拖动分隔条、或无障碍接口调整）。窗口缩放导致的差异不会走到这里，
    /// 因为缩放时我们写入的值本身就是按新宽度算出来的。
    pub fn observe(&mut self, persisted: Option<f32>, total_width: f32) {
        let (Some(persisted), Some(applied)) = (persisted, self.applied) else {
            return;
        };
        if total_width <= 0.0 || (persisted - applied).abs() < EPSILON {
            return;
        }
        let ratio = (persisted / total_width).clamp(MIN_RATIO, MAX_RATIO);
        // 侧栏被拖到极限（贴住最小宽度）时不把它当成比例，否则窗口一大就回不去了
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
        split.observe(Some(900.0), 1440.0);
        assert!((split.ratio() - 0.625).abs() < 0.001);
        assert!(split.user_adjusted());
        // 之后窗口变大，仍按 0.625 分配
        assert!((split.width_for(1920.0) - 1200.0).abs() < 0.01);
    }

    #[test]
    fn ignores_rounding_noise() {
        let mut split = SplitRatio::default();
        split.mark_applied(720.0);
        split.observe(Some(720.3), 1440.0);
        assert!((split.ratio() - 0.5).abs() < f32::EPSILON);
        assert!(!split.user_adjusted());
    }

    #[test]
    fn first_frame_without_state_is_ignored() {
        let mut split = SplitRatio::default();
        split.observe(None, 1440.0);
        assert!((split.ratio() - 0.5).abs() < f32::EPSILON);
    }

    #[test]
    fn clamps_extreme_drag() {
        let mut split = SplitRatio::default();
        split.mark_applied(720.0);
        split.observe(Some(1439.0), 1440.0); // 拖到底
        assert!(split.ratio() <= MAX_RATIO + 1e-6);
        assert!(split.width_for(1440.0) <= 1440.0 - MIN_PANE + 0.01);
    }

    #[test]
    fn reset_returns_to_half() {
        let mut split = SplitRatio::default();
        split.mark_applied(720.0);
        split.observe(Some(300.0), 1440.0);
        assert!(split.user_adjusted());
        split.reset();
        assert!((split.ratio() - 0.5).abs() < f32::EPSILON);
        assert!(!split.user_adjusted());
        assert!(split.applied.is_none());
    }
}
