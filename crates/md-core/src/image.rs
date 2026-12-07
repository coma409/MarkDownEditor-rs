//! 图片解码：本地文件与 `data:` URI（Markdown 里内嵌的 base64 图片）。
//!
//! 很多笔记工具（Typora、VNote、语雀等）把图片以 `data:image/png;base64,...` 的形式
//! 直接写进 Markdown。旧版 Electron 靠浏览器 `<img src>` 就能显示；原生渲染必须自己解码。

use std::io::Cursor;

use base64::Engine as _;

use crate::bitmap::Bitmap;

/// 是不是 `data:` URI。
pub fn is_data_uri(source: &str) -> bool {
    source.len() > 5 && source[..5].eq_ignore_ascii_case("data:")
}

/// 解出来的图片字节 + 头部尺寸（不完整解码，只看尺寸）。
#[derive(Clone, Debug)]
pub struct Probed {
    pub bytes: Vec<u8>,
    /// 原始像素宽高（未缩放）
    pub width: u32,
    pub height: u32,
    pub mime: String,
}

/// 解析 `data:` URI 并读出图片尺寸。
///
/// 只解 base64 + 读图片头，完整解码交给 [`bitmap_from_bytes`]（可在工作线程做）。
pub fn probe_data_uri(uri: &str) -> Result<Probed, String> {
    let body = uri
        .strip_prefix("data:")
        .or_else(|| uri.get(5..))
        .ok_or_else(|| "不是 data: URI".to_string())?;
    let comma = body
        .find(',')
        .ok_or_else(|| "data: URI 缺少逗号分隔".to_string())?;
    let header = &body[..comma];
    let payload = &body[comma + 1..];
    let is_base64 = header.to_ascii_lowercase().ends_with(";base64");
    let mime = if is_base64 {
        &header[..header.len() - ";base64".len()]
    } else {
        header
    }
    .trim()
    .to_string();

    let bytes = if is_base64 {
        // 有些编辑器会把长 base64 折行，空白字符一律忽略
        let cleaned: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
        base64::engine::general_purpose::STANDARD
            .decode(cleaned.as_bytes())
            .map_err(|err| format!("base64 解码失败：{err}"))?
    } else {
        percent_decode(payload)
    };
    if bytes.is_empty() {
        return Err("data: URI 内容为空".to_string());
    }
    let (width, height) = dimensions(&bytes)?;
    Ok(Probed {
        bytes,
        width,
        height,
        mime,
    })
}

/// 只读图片头拿尺寸（不解整张图）。
pub fn dimensions(bytes: &[u8]) -> Result<(u32, u32), String> {
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| format!("无法识别图片格式：{err}"))?;
    reader
        .into_dimensions()
        .map_err(|err| format!("读取图片尺寸失败：{err}"))
}

/// 完整解码为 RGBA 位图。
pub fn bitmap_from_bytes(bytes: &[u8]) -> Result<Bitmap, String> {
    let decoded = image::load_from_memory(bytes)
        .map_err(|err| format!("解码图片失败：{err}"))?
        .to_rgba8();
    let (width, height) = decoded.dimensions();
    Ok(Bitmap {
        width,
        height,
        rgba: decoded.into_raw(),
        premultiplied: false,
        baseline: None,
    })
}

/// `%XX` 与 `+` 的百分号解码（非 base64 的 data URI 用）。
fn percent_decode(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                if let Some(value) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                    out.push(value);
                    index += 3;
                    continue;
                }
                out.push(b'%');
                index += 1;
            }
            other => {
                out.push(other);
                index += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2×3 的纯红 PNG（本仓库自造，避免外链）
    const RED_PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAADCAYAAAC56t6BAAAAEUlEQVR42mP4z8DwH4QZMBgAoXkL9TArBRkAAAAASUVORK5CYII=";

    #[test]
    fn detects_data_uri() {
        assert!(is_data_uri(RED_PNG));
        assert!(is_data_uri("DATA:image/png;base64,AAAA"));
        assert!(!is_data_uri("images/a.png"));
        assert!(!is_data_uri("https://example.com/a.png"));
    }

    #[test]
    fn probes_and_decodes_inline_png() {
        let probed = probe_data_uri(RED_PNG).expect("应能解析");
        assert_eq!((probed.width, probed.height), (2, 3));
        assert_eq!(probed.mime, "image/png");
        let bitmap = bitmap_from_bytes(&probed.bytes).expect("应能解码");
        assert_eq!((bitmap.width, bitmap.height), (2, 3));
        assert_eq!(bitmap.rgba.len(), 2 * 3 * 4);
    }

    #[test]
    fn tolerates_wrapped_base64() {
        let wrapped = RED_PNG.replace(",", ",
  ");
        let probed = probe_data_uri(&wrapped).expect("折行也要能解");
        assert_eq!((probed.width, probed.height), (2, 3));
    }

    #[test]
    fn rejects_broken_payload() {
        assert!(probe_data_uri("data:image/png;base64,!!!!").is_err());
        assert!(probe_data_uri("data:image/png;base64,").is_err());
        assert!(probe_data_uri("images/a.png").is_err());
    }

    #[test]
    fn reports_empty_payload_after_decode() {
        // 合法 base64 但不是图片
        assert!(probe_data_uri("data:image/png;base64,QUJD").is_err());
    }
}
