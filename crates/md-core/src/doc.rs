//! 文档模型与文件读写（对应旧版 Vuex 里的 tab 状态 + 主进程的 fs 调用）。

use std::fs;
use std::path::{Path, PathBuf};

/// 一个打开中的文档。
#[derive(Clone, Debug)]
pub struct Document {
    /// 标签页标题（文件名去掉扩展名；未落盘时为 "Untitled N"）
    pub title: String,
    /// 绑定的磁盘路径；`None` = 还没保存过
    pub path: Option<PathBuf>,
    /// 正文
    pub text: String,
    /// 自上次保存/加载以来是否有改动
    pub dirty: bool,
}

impl Document {
    /// 新建空白文档。
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            path: None,
            text: String::new(),
            dirty: false,
        }
    }

    /// 从磁盘读取（UTF-8；非法字节用替换字符兜底，不丢内容）。
    pub fn open(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref().to_path_buf();
        let bytes = fs::read(&path).map_err(|err| format!("读取失败 {}：{err}", path.display()))?;
        let text = decode(&bytes);
        Ok(Self {
            title: file_stem(&path),
            path: Some(path),
            text,
            dirty: false,
        })
    }

    /// 保存到当前路径；没有路径时返回错误（调用方应改用 `save_as`）。
    pub fn save(&mut self) -> Result<(), String> {
        match &self.path {
            Some(path) => self.save_as(path.clone()),
            None => Err("文档还没有保存路径".to_string()),
        }
    }

    /// 另存为指定路径（同时更新标题与 dirty 标记）。
    pub fn save_as(&mut self, path: impl AsRef<Path>) -> Result<(), String> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|err| format!("创建目录失败 {}：{err}", parent.display()))?;
            }
        }
        fs::write(&path, self.text.as_bytes())
            .map_err(|err| format!("写入失败 {}：{err}", path.display()))?;
        self.title = file_stem(&path);
        self.path = Some(path);
        self.dirty = false;
        Ok(())
    }

    /// 文件名（含扩展名），未落盘返回标题。
    pub fn file_name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| self.title.clone())
    }

    /// 标签页显示名（带未保存星号）。
    pub fn display_title(&self) -> String {
        if self.dirty {
            format!("{} *", self.title)
        } else {
            self.title.clone()
        }
    }
}

fn decode(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => String::from_utf8_lossy(bytes).to_string(),
    }
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_else(|| "Untitled".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!("md-core-doc-test-{}-{name}.md", std::process::id()));
        path
    }

    #[test]
    fn saves_and_reopens_utf8_document() {
        let path = temp_path("roundtrip");
        let mut doc = Document::new("Untitled");
        doc.text = "# 中文标题\n\n正文".to_string();
        doc.dirty = true;
        doc.save_as(&path).expect("应能保存");
        assert!(!doc.dirty);
        assert_eq!(doc.title, format!("md-core-doc-test-{}-roundtrip", std::process::id()));

        let reopened = Document::open(&path).expect("应能读取");
        assert_eq!(reopened.text, doc.text);
        assert!(!reopened.dirty);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn reports_display_title_with_dirty_mark() {
        let mut doc = Document::new("Tab1");
        assert_eq!(doc.display_title(), "Tab1");
        doc.dirty = true;
        assert_eq!(doc.display_title(), "Tab1 *");
    }

    #[test]
    fn rejects_save_without_path() {
        let mut doc = Document::new("Untitled");
        assert!(doc.save().is_err());
    }
}
