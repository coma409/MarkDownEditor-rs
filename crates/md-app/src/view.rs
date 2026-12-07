//! 浏览模式：分栏 / 仅源码 / 仅渲染。
//!
//! 对应 VNote 的阅读模式切换（只读渲染 / 只读源码 / 分栏）。三者只影响“画哪几块”，
//! 不影响文档状态：切到仅渲染再切回来，光标、滚动位置、未保存标记都在。

/// 浏览模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewMode {
    /// 左右分栏（默认）
    #[default]
    Split,
    /// 只显示源码窗口
    Source,
    /// 只显示渲染窗口
    Preview,
}

impl ViewMode {
    /// 是否显示源码窗口 / 渲染窗口。
    pub fn shows(self) -> (bool, bool) {
        match self {
            Self::Split => (true, true),
            Self::Source => (true, false),
            Self::Preview => (false, true),
        }
    }

    /// 循环切换（`Ctrl+P`）：分栏 → 仅源码 → 仅渲染 → 分栏。
    pub fn next(self) -> Self {
        match self {
            Self::Split => Self::Source,
            Self::Source => Self::Preview,
            Self::Preview => Self::Split,
        }
    }

    /// 菜单与状态栏里的显示名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Split => "分栏",
            Self::Source => "仅源码",
            Self::Preview => "仅渲染",
        }
    }

    /// 状态栏里的简短描述。
    pub fn status(self) -> &'static str {
        match self {
            Self::Split => "",
            Self::Source => "浏览模式：仅源码（Ctrl+P 切换）",
            Self::Preview => "浏览模式：仅渲染（Ctrl+P 切换）",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_shows_both_panes() {
        assert_eq!(ViewMode::Split.shows(), (true, true));
    }

    #[test]
    fn source_hides_preview() {
        assert_eq!(ViewMode::Source.shows(), (true, false));
    }

    #[test]
    fn preview_hides_source() {
        assert_eq!(ViewMode::Preview.shows(), (false, true));
    }

    #[test]
    fn cycles_through_three_modes_and_returns() {
        let mut mode = ViewMode::default();
        assert_eq!(mode, ViewMode::Split);
        mode = mode.next();
        assert_eq!(mode, ViewMode::Source);
        mode = mode.next();
        assert_eq!(mode, ViewMode::Preview);
        mode = mode.next();
        assert_eq!(mode, ViewMode::Split, "三次切换应回到起点");
    }

    #[test]
    fn every_mode_keeps_at_least_one_pane() {
        for mode in [ViewMode::Split, ViewMode::Source, ViewMode::Preview] {
            let (editor, preview) = mode.shows();
            assert!(editor || preview, "{mode:?} 两侧都关掉了");
        }
    }
}
