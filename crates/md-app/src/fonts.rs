//! 中文字体安装。
//!
//! egui 自带字体只覆盖拉丁字母，中文会显示成方块。这里从系统字体目录挑一款真正可用
//! 的 CJK 字体挂到 egui 的字体回退链上（等宽族也挂，保证代码块里的中文正常），
//! 另外把粗体字面挂成 `bold` 字体族，`**加粗**` 才有真正的粗体（而不是靠放大字号假装）。

use std::sync::Arc;

use eframe::egui;
use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};

/// 正文字体候选：(路径, TTC 内索引)
const REGULAR_CANDIDATES: &[(&str, u32)] = &[
    ("C:/Windows/Fonts/msyh.ttc", 0),      // 微软雅黑
    ("C:/Windows/Fonts/msyh.ttf", 0),
    ("C:/Windows/Fonts/simhei.ttf", 0),    // 黑体
    ("C:/Windows/Fonts/Deng.ttf", 0),      // 等线
    ("C:/Windows/Fonts/simsun.ttc", 0),    // 宋体
    ("C:/Windows/Fonts/NotoSansSC-VF.ttf", 0),
    ("C:/Windows/Fonts/msjh.ttc", 0),      // 微软正黑（繁体）
];

/// 粗体字面候选
const BOLD_CANDIDATES: &[(&str, u32)] = &[
    ("C:/Windows/Fonts/msyhbd.ttc", 0),
    ("C:/Windows/Fonts/Dengb.ttf", 0),
    ("C:/Windows/Fonts/simhei.ttf", 0),
];

fn load(path: &str, index: u32) -> Option<egui::FontData> {
    let bytes = std::fs::read(path).ok()?;
    let blob: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(bytes);
    Some(egui::FontData::from_blob(blob, index))
}

/// 给 egui 装 CJK 字体（正文回退 + 粗体族），返回实际使用的主字体路径。
pub fn install(ctx: &egui::Context) -> Option<String> {
    let mut used = None;
    for (path, index) in REGULAR_CANDIDATES {
        let Some(data) = load(path, *index) else {
            continue;
        };
        ctx.add_font(FontInsert::new(
            "cjk-regular",
            data,
            vec![
                InsertFontFamily {
                    family: egui::FontFamily::Proportional,
                    priority: FontPriority::Lowest,
                },
                InsertFontFamily {
                    family: egui::FontFamily::Monospace,
                    priority: FontPriority::Lowest,
                },
            ],
        ));
        used = Some((*path).to_string());
        break;
    }

    // 粗体：优先用同一字体的粗体字面
    let bold_family = egui::FontFamily::Name("bold".into());
    let mut bold_done = false;
    for (path, index) in BOLD_CANDIDATES {
        let Some(data) = load(path, *index) else {
            continue;
        };
        ctx.add_font(FontInsert::new(
            "cjk-bold",
            data,
            vec![InsertFontFamily {
                family: bold_family.clone(),
                priority: FontPriority::Highest,
            }],
        ));
        bold_done = true;
        break;
    }
    if !bold_done {
        // 没有粗体字面就把正文字体也挂到 bold 族，至少不会掉字
        if let Some(path) = used.clone() {
            if let Some(data) = load(&path, 0) {
                ctx.add_font(FontInsert::new(
                    "cjk-bold-fallback",
                    data,
                    vec![InsertFontFamily {
                        family: bold_family,
                        priority: FontPriority::Lowest,
                    }],
                ));
            }
        }
    }

    used
}
