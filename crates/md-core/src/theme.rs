//! 预览主题：颜色、字号、间距。原生渲染器与 HTML 导出共用一套取值。

/// RGB 颜色（避免让 md-core 依赖 egui）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn css(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }

    pub fn tuple(self) -> (u8, u8, u8) {
        (self.0, self.1, self.2)
    }
}

/// 预览主题。默认值贴近旧版：白底、深灰正文、边框用 #000/#ccc。
#[derive(Clone, Debug)]
pub struct Theme {
    pub text: Rgb,
    pub heading: Rgb,
    pub muted: Rgb,
    pub link: Rgb,
    pub rule: Rgb,
    pub table_border: Rgb,
    pub table_header_bg: Rgb,
    pub quote_bar: Rgb,
    pub code_text: Rgb,
    pub code_bg: Rgb,
    pub inline_code_bg: Rgb,
    pub error: Rgb,
    /// 正文像素字号
    pub body_px: f32,
    /// 代码字号（等宽）
    pub code_px: f32,
    /// 公式 1em 对应像素
    pub math_px: f32,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            text: Rgb(0x33, 0x33, 0x33),
            heading: Rgb(0x1a, 0x1a, 0x1a),
            muted: Rgb(0x6a, 0x73, 0x7a),
            link: Rgb(0x26, 0x8b, 0xd2),
            rule: Rgb(0xdd, 0xdd, 0xdd),
            table_border: Rgb(0xcc, 0xcc, 0xcc),
            table_header_bg: Rgb(0xf7, 0xf7, 0xf7),
            quote_bar: Rgb(0xd0, 0xd7, 0xde),
            code_text: Rgb(0x33, 0x33, 0x33),
            code_bg: Rgb(0xf6, 0xf8, 0xfa),
            inline_code_bg: Rgb(0xf2, 0xf2, 0xf2),
            error: Rgb(0xc0, 0x39, 0x2b),
            body_px: 16.0,
            code_px: 14.0,
            math_px: 18.0,
        }
    }
}

impl Theme {
    /// 标题字号：h1..h6
    pub fn heading_px(&self, level: u8) -> f32 {
        let scale = match level {
            1 => 1.9,
            2 => 1.6,
            3 => 1.32,
            4 => 1.15,
            5 => 1.05,
            _ => 1.0,
        };
        self.body_px * scale
    }

    /// 代码块背景色（导出时跟随 syntect 主题）。
    pub fn code_export_bg(&self) -> String {
        crate::highlight::background_css()
    }
}
