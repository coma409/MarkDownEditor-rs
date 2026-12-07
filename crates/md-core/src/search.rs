//! 查找 / 替换（对应旧版 `src/methods/searchandreplace.ts`）。
//!
//! 行为对齐旧实现：默认**忽略大小写**（旧版 `new RegExp(term, 'gi')`），
//! 非正则模式按字面量匹配并转义元字符。

use regex::{Regex, RegexBuilder};

/// 一处匹配（**字节**偏移，调用方需要字符偏移时自行换算）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub start: usize,
    pub end: usize,
}

impl Match {
    pub fn len(&self) -> usize {
        self.end - self.start
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }
}

fn build(needle: &str, is_regex: bool) -> Result<Regex, String> {
    let pattern = if is_regex {
        needle.to_string()
    } else {
        regex::escape(needle)
    };
    RegexBuilder::new(&pattern)
        .case_insensitive(true)
        .multi_line(true)
        .build()
        .map_err(|err| format!("正则表达式无效：{err}"))
}

/// 找出全部匹配；`needle` 为空或正则非法时返回错误。
pub fn find_all(haystack: &str, needle: &str, is_regex: bool) -> Result<Vec<Match>, String> {
    if needle.is_empty() {
        return Ok(Vec::new());
    }
    let regex = build(needle, is_regex)?;
    Ok(regex
        .find_iter(haystack)
        .map(|m| Match {
            start: m.start(),
            end: m.end(),
        })
        .collect())
}

/// "下一处"：从 `from` 往后找第一个起点 >= from 的匹配，找不到则回到第一处。
pub fn next_match(matches: &[Match], from: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    Some(
        matches
            .iter()
            .position(|m| m.start >= from)
            .unwrap_or(0),
    )
}

/// "上一处"：从 `from` 往前找最后一个终点 <= from 的匹配，找不到则回到最后一处。
pub fn prev_match(matches: &[Match], from: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    Some(
        matches
            .iter()
            .rposition(|m| m.end <= from)
            .unwrap_or(matches.len() - 1),
    )
}

/// 替换第 `index` 处匹配。
pub fn replace_at(text: &str, matches: &[Match], index: usize, replacement: &str) -> Option<String> {
    let m = matches.get(index)?;
    let mut out = String::with_capacity(text.len() + replacement.len());
    out.push_str(&text[..m.start]);
    out.push_str(replacement);
    out.push_str(&text[m.end..]);
    Some(out)
}

/// 替换全部匹配。
pub fn replace_all(text: &str, needle: &str, is_regex: bool, replacement: &str) -> Result<String, String> {
    if needle.is_empty() {
        return Ok(text.to_string());
    }
    let regex = build(needle, is_regex)?;
    Ok(regex.replace_all(text, replacement).into_owned())
}

/// 把字节偏移换算成字符偏移（egui 的 TextEdit 用字符下标）。
pub fn byte_to_char(text: &str, byte: usize) -> usize {
    if byte >= text.len() {
        return text.chars().count();
    }
    text[..byte].chars().count()
}

/// 把字符偏移换算成字节偏移。
pub fn char_to_byte(text: &str, ch: usize) -> usize {
    text.char_indices()
        .nth(ch)
        .map(|(byte, _)| byte)
        .unwrap_or(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_case_insensitively() {
        let matches = find_all("Foo foo FOO", "foo", false).unwrap();
        assert_eq!(matches.len(), 3);
    }

    #[test]
    fn escapes_regex_metacharacters_by_default() {
        let matches = find_all("a.b axb", "a.b", false).unwrap();
        assert_eq!(matches.len(), 1);
        let matches = find_all("a.b axb", "a.b", true).unwrap();
        assert_eq!(matches.len(), 2);
    }

    #[test]
    fn navigates_forward_and_backward() {
        let matches = find_all("x1 x2 x3", "x", false).unwrap();
        assert_eq!(next_match(&matches, 0), Some(0));
        assert_eq!(next_match(&matches, 1), Some(1));
        assert_eq!(next_match(&matches, 999), Some(0), "越界应回到第一处");
        assert_eq!(prev_match(&matches, 999), Some(2));
        assert_eq!(prev_match(&matches, 0), Some(2), "越界应回到最后一处");
    }

    #[test]
    fn replaces_single_and_all() {
        let text = "x1 x2 x3";
        let matches = find_all(text, "x", false).unwrap();
        assert_eq!(replace_at(text, &matches, 1, "Y").unwrap(), "x1 Y2 x3");
        assert_eq!(replace_all(text, "x", false, "Y").unwrap(), "Y1 Y2 Y3");
    }

    #[test]
    fn converts_offsets_for_unicode() {
        let text = "中文abc";
        assert_eq!(char_to_byte(text, 2), 6);
        assert_eq!(byte_to_char(text, 6), 2);
    }

    #[test]
    fn reports_bad_regex() {
        assert!(find_all("abc", "([a-z", true).is_err());
    }
}
