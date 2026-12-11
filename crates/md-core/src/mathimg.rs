//! 数学公式渲染：katex-rs（KaTeX 的 Rust 实现）版式 → 原生位图 / SVG。
//!
//! 对照旧实现：浏览器里的 KaTeX + auto-render 扩展。这里没有 DOM：
//! `katex-native` 把 KaTeX 的 CSS 规则用字体度量算成显示列表，
//! 再直接光栅化（预览）或写成独立 SVG（HTML 导出）。

use std::sync::{Arc, OnceLock};

use katex_native::katex::KatexContext;
use katex_native::{Layout, layout};
use resvg::tiny_skia;
use resvg::usvg;

use crate::bitmap::Bitmap;

/// 全局 KaTeX 上下文（函数表/符号表，构造一次复用）。
pub fn context() -> &'static KatexContext {
    static CONTEXT: OnceLock<KatexContext> = OnceLock::new();
    CONTEXT.get_or_init(KatexContext::default)
}

fn css_color(fg: (u8, u8, u8)) -> String {
    format!("rgb({},{},{})", fg.0, fg.1, fg.2)
}

/// 公式进入引擎前的统一准备：实体解码 + 已知缺陷改写（见 [`crate::texfix`]）。
fn prepare(tex: &str) -> String {
    let decoded = decode_entities(tex.trim());
    crate::texfix::rewrite(&decoded)
}


/// 解码公式里的 HTML 实体。
///
/// 旧版公式由浏览器 DOM 读出来，`&vert;` 这类实体会先被浏览器解码；原生渲染没有这一层，
/// 需要自己补上，否则 KaTeX 会把 `&vert;` 当成非法字符（`Expected 'EOF', got '&'`）。
pub fn decode_entities(tex: &str) -> String {
    if !tex.contains('&') {
        return tex.to_string();
    }
    let mut out = String::with_capacity(tex.len());
    let mut rest = tex;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let tail = &rest[index..];
        match decode_one(tail) {
            Some((decoded, consumed)) => {
                out.push_str(&decoded);
                rest = &tail[consumed..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn decode_one(text: &str) -> Option<(String, usize)> {
    let end = text.find(';')?;
    if end > 12 {
        return None;
    }
    let body = &text[1..end];
    let consumed = end + 1;
    if let Some(number) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
        let code = u32::from_str_radix(number, 16).ok()?;
        return char::from_u32(code).map(|c| (c.to_string(), consumed));
    }
    if let Some(number) = body.strip_prefix('#') {
        let code: u32 = number.parse().ok()?;
        return char::from_u32(code).map(|c| (c.to_string(), consumed));
    }
    let decoded = match body {
        "vert" => "|",
        "Vert" => "\\vert ",
        "amp" | "AMP" => "&",
        "lt" | "LT" => "<",
        "gt" | "GT" => ">",
        "quot" | "QUOT" => "\"",
        "apos" => "'",
        "nbsp" | "ensp" | "emsp" | "thinsp" => " ",
        "times" => "\\times",
        "divide" => "\\div",
        "plusmn" => "\\pm",
        "minus" => "-",
        "le" | "leq" => "\\le",
        "ge" | "geq" => "\\ge",
        "ne" | "neq" => "\\ne",
        "middot" => "\\cdot",
        "sdot" => "\\cdot",
        "infin" => "\\infty",
        "sum" => "\\sum",
        "prod" => "\\prod",
        "int" => "\\int",
        "radic" => "\\sqrt",
        "rarr" | "rightarrow" => "\\to",
        "larr" | "leftarrow" => "\\leftarrow",
        "harr" | "leftrightarrow" => "\\leftrightarrow",
        "there4" => "\\therefore",
        "becaus" => "\\because",
        "forall" => "\\forall",
        "exist" => "\\exists",
        "empty" => "\\emptyset",
        "isin" => "\\in",
        "notin" => "\\notin",
        "sub" => "\\subset",
        "sup" => "\\supset",
        "and" => "\\wedge",
        "or" => "\\vee",
        "ang" => "\\angle",
        "perp" => "\\perp",
        "sim" => "\\sim",
        "cong" => "\\cong",
        "asymp" => "\\approx",
        "equiv" => "\\equiv",
        "alpha" | "beta" | "gamma" | "delta" | "epsilon" | "zeta" | "eta" | "theta"
        | "iota" | "kappa" | "lambda" | "mu" | "nu" | "xi" | "omicron" | "pi" | "rho"
        | "sigma" | "tau" | "upsilon" | "phi" | "chi" | "psi" | "omega" => {
            return Some((format!("\\{body}"), consumed));
        }
        "Alpha" | "Beta" | "Gamma" | "Delta" | "Epsilon" | "Zeta" | "Eta" | "Theta"
        | "Iota" | "Kappa" | "Lambda" | "Mu" | "Nu" | "Xi" | "Omicron" | "Pi" | "Rho"
        | "Sigma" | "Tau" | "Upsilon" | "Phi" | "Chi" | "Psi" | "Omega" => {
            return Some((format!("\\{body}"), consumed));
        }
        _ => return None,
    };
    Some((decoded.to_string(), consumed))
}


/// 公式光栅化结果。
struct Raster {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    baseline: f32,
}

/// 渲染公式用的字体库：KaTeX 自带字体 + **系统字体**。
///
/// `katex-native` 自带的 `raster::svg_options()` 只注册了 KaTeX 那 20 个字体文件，
/// 而 KaTeX 字体里没有 CJK 字形，所以 `$\text{中文}$` 这类公式会排出一片空白。
/// 这里把系统字体也加进同一个库：usvg 0.50 在缺失字形时会**逐字形回退**
/// （见 `usvg::text::FontResolver::select_fallback`），中文就由微软雅黑之类的字体补上。
/// 公式光栅化用的字体解析器：KaTeX 自带字体 + 系统字体（CJK 兜底）。
///
/// usvg 0.51 起字体不再挂在 `Options.fontdb` 上，而是作为 `Resolvers.font` 传入。
fn font_resolver() -> &'static usvg::FontdbResolver {
    static RESOLVER: OnceLock<usvg::FontdbResolver> = OnceLock::new();
    RESOLVER.get_or_init(|| {
        usvg::FontdbResolver::new(|| {
            let mut db = usvg::fontdb::Database::new();
            for file in katex_native::FONTS {
                db.push_face_info(usvg::fontdb::FaceInfo {
                    id: usvg::fontdb::ID::dummy(),
                    source: usvg::fontdb::Source::Binary(Arc::new(file.data)),
                    index: 0,
                    families: vec![(
                        file.font.family.name().to_owned(),
                        usvg::fontdb::Language::English_UnitedStates,
                    )],
                    post_script_name: file.postscript_name(),
                    style: if file.font.italic {
                        usvg::fontdb::Style::Italic
                    } else {
                        usvg::fontdb::Style::Normal
                    },
                    weight: if file.font.bold {
                        usvg::fontdb::Weight::BOLD
                    } else {
                        usvg::fontdb::Weight::NORMAL
                    },
                    stretch: usvg::fontdb::Stretch::Normal,
                    monospaced: false,
                });
            }
            // 系统字体（CJK 兜底）：`C:\Windows\Fonts` 扫一次，结果常驻
            db.load_system_fonts();
            db
        })
    })
}

fn svg_options() -> usvg::Options {
    usvg::Options::default()
}

fn svg_resolvers() -> usvg::Resolvers<'static> {
    usvg::Resolvers {
        font: font_resolver(),
        ..usvg::Resolvers::default()
    }
}

/// 公式 → 位图（等价于 `katex_native::raster::rasterize`，但带系统字体回退）。
///
/// **公式编号（`\tag`）要保留**：`katex-native` 的 `rasterize` 会把 `tag` 清掉再出图
/// （它按「单行文字」输出，编号会撑宽基线），我们这里若照抄就表现为「`\tag{1}` 静默消失」。
/// 改成按允许编号的方式出 SVG：`to_svg` 会在公式后留 1em 再画编号，与 KaTeX 的行内表现一致。
fn rasterize(laid_out: &Layout, px_per_em: f64, fg: (u8, u8, u8)) -> Option<Raster> {
    let css = css_color(fg);
    let source = katex_native::svg::to_svg(laid_out, px_per_em, &css);
    let tree = usvg::Tree::from_str(&source, &svg_options(), &svg_resolvers()).ok()?;
    let size = tree.size().to_int_size();
    let mut pixmap = tiny_skia::Pixmap::new(size.width(), size.height())?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    Some(Raster {
        width: pixmap.width(),
        height: pixmap.height(),
        rgba: pixmap
            .pixels()
            .iter()
            .flat_map(|pixel| {
                let pixel = pixel.demultiply();
                [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()]
            })
            .collect(),
        baseline: (laid_out.height * px_per_em) as f32,
    })
}

/// 把 TeX 公式排好版并光栅化为位图。
///
/// * `px_per_em` —— 1em 对应多少像素（一般取当前字号的像素值）
/// * `fg` —— 未被 `\color` 覆盖时的文字颜色
pub fn render(tex: &str, display: bool, px_per_em: f64, fg: (u8, u8, u8)) -> Result<Bitmap, String> {
    let tex = prepare(tex);
    if tex.is_empty() {
        return Err("空公式".to_string());
    }
    let laid_out = layout(context(), &tex, display).map_err(|err| format!("公式解析失败：{err}"))?;
    let raster = rasterize(&laid_out, px_per_em, fg).ok_or_else(|| "公式为空".to_string())?;
    Ok(Bitmap {
        width: raster.width,
        height: raster.height,
        rgba: raster.rgba,
        premultiplied: false,
        baseline: Some(raster.baseline),
    })
}

/// 把 TeX 公式输出为独立 SVG（自包含 HTML 导出用）。
///
/// `display` 为真时按行间公式排版：`block_width_em` 是可用宽度（em），
/// 公式居中、编号贴右边——与浏览器里 KaTeX 的 display 模式一致。
pub fn svg(
    tex: &str,
    display: bool,
    px_per_em: f64,
    fg: (u8, u8, u8),
    block_width_em: f64,
) -> Result<String, String> {
    let tex = prepare(tex);
    if tex.is_empty() {
        return Err("空公式".to_string());
    }
    let laid_out = layout(context(), &tex, display).map_err(|err| format!("公式解析失败：{err}"))?;
    let paint = css_color(fg);
    Ok(if display {
        katex_native::svg::to_svg_display(&laid_out, px_per_em, &paint, block_width_em)
    } else {
        katex_native::svg::to_svg(&laid_out, px_per_em, &paint)
    })
}

/// 公式的排版尺寸（em）：(宽, 基线以上高度, 基线以下深度)。
pub fn measure(tex: &str, display: bool) -> Option<(f64, f64, f64)> {
    let tex = prepare(tex);
    let laid_out = layout(context(), &tex, display).ok()?;
    Some((laid_out.width, laid_out.height, laid_out.depth))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_inline_formula_to_bitmap() {
        let bitmap = render("a^2+b^2=c^2", false, 18.0, (30, 30, 30)).expect("公式应能渲染");
        assert!(
            bitmap.width > 10 && bitmap.height > 5,
            "位图尺寸异常: {}x{}",
            bitmap.width,
            bitmap.height
        );
        assert_eq!(
            bitmap.rgba.len(),
            (bitmap.width * bitmap.height * 4) as usize
        );
    }

    #[test]
    fn renders_display_formula_to_svg() {
        let svg = svg("\\int_0^1 x^2\\,dx = \\frac{1}{3}", true, 20.0, (0, 0, 0), 40.0)
            .expect("公式应能出 SVG");
        assert!(
            svg.contains("<svg"),
            "SVG 输出异常: {}",
            &svg[..svg.len().min(120)]
        );
    }

    #[test]
    fn measures_formula() {
        let (width, height, depth) = measure("x", false).expect("应能量出尺寸");
        assert!(width > 0.0 && height > 0.0 && depth >= 0.0);
    }

    /// 公式里夹杂中文（KaTeX 字体没有 CJK 字形，必须靠系统字体回退补上）。
    #[test]
    fn renders_cjk_inside_formula() {
        let bitmap = render(r"\text{中文} + \frac{1}{2}", false, 20.0, (0, 0, 0))
            .expect("带中文的公式应能渲染");
        assert!(bitmap.width > 20, "宽度异常: {}", bitmap.width);
        let dark = bitmap.rgba.chunks(4).filter(|pixel| pixel[3] > 40).count();
        assert!(dark > 50, "几乎没有画出像素（字形缺失）：{dark}");
        // 纯中文公式也要有像素（早先会是一片空白）
        let only_cjk = render(r"\text{速度}", false, 20.0, (0, 0, 0)).expect("纯中文公式应能渲染");
        let dark_cjk = only_cjk.rgba.chunks(4).filter(|pixel| pixel[3] > 40).count();
        assert!(dark_cjk > 30, "纯中文公式没画出字形：{dark_cjk}");
    }

    #[test]
    fn rejects_empty_formula() {
        assert!(render("   ", false, 16.0, (0, 0, 0)).is_err());
    }
}
