//! `md-cli` —— 无头转换工具。
//!
//! 用途有二：给 GUI 之外的自动化验收提供入口；批量把 Markdown 导成 HTML。
//!
//! ```text
//! md-cli convert demo.md -o demo.html
//! md-cli math "a^2+b^2=c^2" --display
//! md-cli diagram mermaid demo.mmd -o demo.svg
//! ```

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => {
            print_usage();
            ExitCode::SUCCESS
        }
        Some("convert") => match cmd_convert(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => fail(&err),
        },
        Some("math") => match cmd_math(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => fail(&err),
        },
        Some("diagram") => match cmd_diagram(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => fail(&err),
        },
        Some("help") | Some("--help") | Some("-h") => {
            print_usage();
            ExitCode::SUCCESS
        }
        Some(other) => fail(&format!("未知子命令：{other}")),
    }
}

fn fail(message: &str) -> ExitCode {
    eprintln!("错误：{message}");
    ExitCode::FAILURE
}

fn print_usage() {
    println!(
        "md-cli —— 纯 Rust Markdown 渲染内核的无头入口

用法：
  md-cli convert <输入.md> [-o 输出.html] [--title 标题]
  md-cli math <TeX 公式> [--display] [-o 输出.svg|输出.png] [--px 18]
  md-cli diagram <mermaid|plantuml|chart> <输入文件> [-o 输出.svg|输出.png] [--scale 2]

不给 -o 时，convert 输出到标准输出；其余子命令输出统计信息。"
    );
}

struct Opts {
    input: PathBuf,
    output: Option<PathBuf>,
    title: Option<String>,
    display: bool,
    px: f64,
    scale: f32,
}

fn parse_opts(args: &[String]) -> Result<Opts, String> {
    let mut opts = Opts {
        input: PathBuf::new(),
        output: None,
        title: None,
        display: false,
        px: 18.0,
        scale: 2.0,
    };
    let mut positional: Vec<String> = Vec::new();
    let mut iter = args.iter().peekable();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-o" | "--output" => {
                let value = iter.next().ok_or("`-o` 缺少路径")?;
                opts.output = Some(PathBuf::from(value));
            }
            "--title" => {
                let value = iter.next().ok_or("`--title` 缺少文本")?;
                opts.title = Some(value.clone());
            }
            "--display" => opts.display = true,
            "--px" => {
                let value = iter.next().ok_or("`--px` 缺少数值")?;
                opts.px = value.parse().map_err(|_| format!("`--px` 数值无效：{value}"))?;
            }
            "--scale" => {
                let value = iter.next().ok_or("`--scale` 缺少数值")?;
                opts.scale = value.parse().map_err(|_| format!("`--scale` 数值无效：{value}"))?;
            }
            other if other.starts_with('-') && other.len() > 1 => {
                return Err(format!("未知选项：{other}"));
            }
            _ => positional.push(arg.clone()),
        }
    }
    opts.input = positional
        .first()
        .map(PathBuf::from)
        .ok_or("缺少输入参数")?;
    Ok(opts)
}

fn cmd_convert(args: &[String]) -> Result<(), String> {
    let opts = parse_opts(args)?;
    let markdown = read_text(&opts.input)?;
    let title = opts
        .title
        .clone()
        .or_else(|| {
            opts.input
                .file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
        })
        .unwrap_or_else(|| "Markdown".to_string());
    let html = md_core::to_html(&markdown, &title);
    write_output(opts.output.as_deref(), html.as_bytes())?;
    if let Some(path) = &opts.output {
        println!(
            "已导出 {} → {}（{} 字节）",
            opts.input.display(),
            path.display(),
            html.len()
        );
    }
    Ok(())
}

fn cmd_math(args: &[String]) -> Result<(), String> {
    let opts = parse_opts(args)?;
    // 参数既可以是公式文本本身，也可以是一个装着公式的文件
    let tex = if opts.input.is_file() {
        read_text(&opts.input)?
    } else {
        opts.input.to_string_lossy().to_string()
    };
    match &opts.output {
        Some(path) if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png")) => {
            let bitmap = md_core::mathimg::render(&tex, opts.display, opts.px, (0, 0, 0))?;
            let image = image_from_bitmap(&bitmap)?;
            image
                .save(path)
                .map_err(|err| format!("写出 PNG 失败 {}：{err}", path.display()))?;
            println!("公式 → {}（{}x{}）", path.display(), bitmap.width, bitmap.height);
        }
        Some(path) => {
            let svg = md_core::mathimg::svg(&tex, opts.display, opts.px, (0, 0, 0), 40.0)?;
            write_output(Some(path), svg.as_bytes())?;
            println!("公式 → {}（{} 字节 SVG）", path.display(), svg.len());
        }
        None => {
            let svg = md_core::mathimg::svg(&tex, opts.display, opts.px, (0, 0, 0), 40.0)?;
            println!("{svg}");
        }
    }
    Ok(())
}

fn cmd_diagram(args: &[String]) -> Result<(), String> {
    let mut kind = None;
    let mut rest: Vec<String> = Vec::new();
    for arg in args {
        match arg.as_str() {
            "mermaid" if kind.is_none() => kind = Some(md_core::DiagramKind::Mermaid),
            "plantuml" | "puml" if kind.is_none() => kind = Some(md_core::DiagramKind::Plantuml),
            "chart" | "xychart" if kind.is_none() => kind = Some(md_core::DiagramKind::Chart),
            _ => rest.push(arg.clone()),
        }
    }
    let kind = kind.ok_or("缺少图表类型（mermaid|plantuml|chart）")?;
    let opts = parse_opts(&rest)?;
    let source = read_text(&opts.input)?;
    match &opts.output {
        Some(path) if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png")) => {
            let bitmap = md_core::diagram::render_bitmap(kind, &source, opts.scale)?;
            let image = image_from_bitmap(&bitmap)?;
            image
                .save(path)
                .map_err(|err| format!("写出 PNG 失败 {}：{err}", path.display()))?;
            println!("图表 → {}（{}x{}）", path.display(), bitmap.width, bitmap.height);
        }
        other => {
            let svg = md_core::diagram::render_svg(kind, &source)?;
            write_output(other.as_deref(), svg.as_bytes())?;
            println!("图表（{}）→ {} 字节 SVG", kind.as_str(), svg.len());
        }
    }
    Ok(())
}

fn image_from_bitmap(bitmap: &md_core::Bitmap) -> Result<image::RgbaImage, String> {
    let buffer = image::RgbaImage::from_raw(bitmap.width, bitmap.height, bitmap.rgba.clone())
        .ok_or_else(|| "位图尺寸与数据长度不匹配".to_string())?;
    if bitmap.premultiplied {
        // tiny-skia 产出预乘 alpha，存 PNG 前反预乘
        let mut out = buffer;
        for pixel in out.pixels_mut() {
            let [r, g, b, a] = pixel.0;
            if a > 0 && a < 255 {
                let unpremultiply = |c: u8| ((c as u32 * 255) / a as u32).min(255) as u8;
                *pixel = image::Rgba([unpremultiply(r), unpremultiply(g), unpremultiply(b), a]);
            }
        }
        return Ok(out);
    }
    Ok(buffer)
}

fn read_text(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|err| format!("读取失败 {}：{err}", path.display()))
}

fn write_output(path: Option<&Path>, bytes: &[u8]) -> Result<(), String> {
    match path {
        Some(path) => {
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent)
                        .map_err(|err| format!("创建目录失败 {}：{err}", parent.display()))?;
                }
            }
            fs::write(path, bytes).map_err(|err| format!("写出失败 {}：{err}", path.display()))
        }
        None => {
            use std::io::Write;
            std::io::stdout()
                .write_all(bytes)
                .map_err(|err| format!("写标准输出失败：{err}"))
        }
    }
}
