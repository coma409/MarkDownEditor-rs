//! 命令行与自检开关解析。
//!
//! 这些开关不面向普通用户，但它们是我验证"渲染/滚动/查找"这些难以肉眼判断的行为时
//! 唯一可复现的手段（程序自己截自己的画面、自己滚到某处、自己敲一个字），
//! 所以保留在发布版里，集中在这个文件，不污染 `app.rs` 的界面逻辑。
//!
//! ```text
//! md-app 笔记.md                         正常使用
//! md-app 笔记.md --screenshot out.png    稳定后截屏退出（不依赖窗口层级）
//! md-app 笔记.md --scroll 8600           截图前先把预览滚到 8600px
//! md-app 笔记.md --profile 40 x.csv      记录每帧耗时到 CSV
//! md-app 笔记.md --find 关键词 --find-hit 3   打开查找并跳到第 3 处
//! md-app 笔记.md --trace-scroll t.csv    逐帧记录两侧滚动状态
//! ```

use std::path::PathBuf;

/// 解析出来的启动选项。
#[derive(Default)]
pub struct Options {
    /// 命令行里给出的文件（存在才收）
    pub files: Vec<PathBuf>,
    /// `--screenshot <png>`
    pub shot: Option<PathBuf>,
    /// `--profile <帧数> [csv]`
    pub profile: Option<(u32, PathBuf)>,
    /// `--scroll <像素>`
    pub scroll_to: Option<f32>,
    /// `--find <词>`
    pub find_query: Option<String>,
    /// `--find-hit <第几处>`（已转成 0 基）
    pub find_hit: Option<usize>,
    /// `--find-replace`：以"替换"形态打开面板
    pub show_replace: bool,
    /// `--new-doc`：启动即执行一次新建
    pub new_doc: bool,
    /// `--find-close-at <帧号>`：到第 N 帧自动关面板
    pub close_find_at: Option<u32>,
    /// `--sim-edit [帧号]`：到第 N 帧插入一段文字
    pub sim_edit: Option<u32>,
    /// `--sim-scroll-editor <像素>`
    pub sim_scroll_editor: Option<f32>,
    /// `--sim-user-editor <行号>`
    pub sim_user_editor: Option<usize>,
    /// `--sim-user-preview <行号>`
    pub sim_user_preview: Option<usize>,
    /// `--trace-scroll <csv>`
    pub trace_path: Option<PathBuf>,
    /// `--shot-at <帧号>`：截图前至少等这么多帧（配合别的自检动作）
    pub shot_at: Option<u32>,
    /// `--view <split|source|preview>`：启动即切到该浏览模式
    pub view: Option<String>,
    /// `--shot-delay-ms <毫秒>`：截图前至少等这么久（等外部按键注入用）
    pub shot_delay_ms: Option<u64>,
    /// `--resize-at <帧号>=<宽>x<高>`：到第 N 帧改变窗口尺寸
    pub resize_at: Option<(u32, [f32; 2])>,
    /// `--sim-split-at <帧号>=<像素>`：到第 N 帧模拟"用户把分隔条拖到该宽度"
    pub sim_split_at: Option<(u32, f32)>,
}

/// 解析命令行参数（未知参数若指向存在的文件，按文档打开）。
pub fn parse(argv: Vec<String>) -> Options {
    let mut options = Options::default();
    let mut index = 0;
    while index < argv.len() {
        let arg = argv[index].as_str();
        match arg {
            "--screenshot" => {
                options.shot = argv.get(index + 1).map(PathBuf::from);
                index += 2;
            }
            "--scroll" => {
                options.scroll_to = argv.get(index + 1).and_then(|value| value.parse().ok());
                index += 2;
            }
            "--profile" => {
                let frames = argv
                    .get(index + 1)
                    .and_then(|value| value.parse::<u32>().ok())
                    .unwrap_or(30);
                let has_log = argv
                    .get(index + 2)
                    .is_some_and(|value| !value.starts_with("--"));
                let log = if has_log {
                    PathBuf::from(&argv[index + 2])
                } else {
                    std::env::temp_dir().join("md-app-profile.csv")
                };
                options.profile = Some((frames, log));
                index += if has_log { 3 } else { 2 };
            }
            "--find" => {
                options.find_query = argv.get(index + 1).cloned();
                index += 2;
            }
            "--find-hit" => {
                options.find_hit = argv
                    .get(index + 1)
                    .and_then(|value| value.parse::<usize>().ok())
                    .map(|n| n.saturating_sub(1));
                index += 2;
            }
            "--find-replace" => {
                options.show_replace = true;
                index += 1;
            }
            "--find-close-at" => {
                options.close_find_at = argv.get(index + 1).and_then(|value| value.parse().ok());
                index += 2;
            }
            "--new-doc" => {
                options.new_doc = true;
                index += 1;
            }
            "--sim-edit" => {
                // 帧号可省略（缺省 20）
                let frames = argv.get(index + 1).and_then(|value| value.parse::<u32>().ok());
                options.sim_edit = Some(frames.unwrap_or(20));
                index += if frames.is_some() { 2 } else { 1 };
            }
            "--sim-scroll-editor" => {
                options.sim_scroll_editor =
                    argv.get(index + 1).and_then(|value| value.parse().ok());
                index += 2;
            }
            "--sim-user-editor" => {
                options.sim_user_editor = argv.get(index + 1).and_then(|value| value.parse().ok());
                index += 2;
            }
            "--sim-user-preview" => {
                options.sim_user_preview = argv.get(index + 1).and_then(|value| value.parse().ok());
                index += 2;
            }
            "--trace-scroll" => {
                options.trace_path = argv.get(index + 1).map(PathBuf::from);
                index += 2;
            }
            "--shot-delay-ms" => {
                options.shot_delay_ms = argv.get(index + 1).and_then(|value| value.parse().ok());
                index += 2;
            }
            "--view" => {
                options.view = argv.get(index + 1).map(|value| value.to_ascii_lowercase());
                index += 2;
            }
            "--shot-at" => {
                options.shot_at = argv.get(index + 1).and_then(|value| value.parse().ok());
                index += 2;
            }
            "--resize-at" => {
                options.resize_at = argv.get(index + 1).and_then(|value| {
                    let (frame, size) = value.split_once('=')?;
                    let (width, height) = size.split_once(['x', 'X'])?;
                    Some((
                        frame.trim().parse().ok()?,
                        [width.trim().parse().ok()?, height.trim().parse().ok()?],
                    ))
                });
                index += 2;
            }
            "--sim-split-at" => {
                options.sim_split_at = argv.get(index + 1).and_then(|value| {
                    let (frame, width) = value.split_once('=')?;
                    Some((frame.trim().parse().ok()?, width.trim().parse().ok()?))
                });
                index += 2;
            }
            other => {
                let path = PathBuf::from(other);
                if path.is_file() {
                    options.files.push(path);
                }
                index += 1;
            }
        }
    }
    options
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_str(args: &[&str]) -> Options {
        parse(args.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn reads_simple_switches() {
        let options = parse_str(&["--scroll", "1200", "--new-doc", "--find", "关键词"]);
        assert_eq!(options.scroll_to, Some(1200.0));
        assert!(options.new_doc);
        assert_eq!(options.find_query.as_deref(), Some("关键词"));
    }

    #[test]
    fn find_hit_is_one_based() {
        let options = parse_str(&["--find-hit", "3"]);
        assert_eq!(options.find_hit, Some(2));
        let options = parse_str(&["--find-hit", "0"]);
        assert_eq!(options.find_hit, Some(0), "0 不能下溢");
    }

    #[test]
    fn profile_takes_optional_log_path() {
        let with_log = parse_str(&["--profile", "40", "x.csv"]);
        let (frames, log) = with_log.profile.expect("应有 profile");
        assert_eq!(frames, 40);
        assert_eq!(log, PathBuf::from("x.csv"));

        let without_log = parse_str(&["--profile", "15"]);
        let (frames, log) = without_log.profile.expect("应有 profile");
        assert_eq!(frames, 15);
        assert!(log.ends_with("md-app-profile.csv"));
    }

    #[test]
    fn sim_edit_frame_is_optional() {
        assert_eq!(parse_str(&["--sim-edit", "30"]).sim_edit, Some(30));
        assert_eq!(parse_str(&["--sim-edit"]).sim_edit, Some(20));
    }

    #[test]
    fn ignores_missing_and_unknown_arguments() {
        let options = parse_str(&["--find", "--scroll", "not-a-number", "不存在的文件.md"]);
        assert_eq!(options.find_query.as_deref(), Some("--scroll"));
        assert_eq!(options.scroll_to, None);
        assert!(options.files.is_empty(), "不存在的文件不该被收进来");
    }
}
