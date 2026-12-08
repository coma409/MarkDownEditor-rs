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

/// 查找选项（对应 VNote `FindOptions`：大小写敏感 / 全字匹配 / 正则）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchOptions {
    /// 是否按正则解释关键词
    pub is_regex: bool,
    /// 区分大小写（默认否，与旧版 `new RegExp(term, 'gi')` 一致）
    pub case_sensitive: bool,
    /// 全字匹配（对应 VNote 的 WholeWordOnly）
    pub whole_word: bool,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            is_regex: false,
            case_sensitive: false,
            whole_word: false,
        }
    }
}

impl SearchOptions {
    /// 关掉正则、大小写不敏感（旧行为）
    pub fn literal() -> Self {
        Self::default()
    }

    pub fn with_regex(mut self, yes: bool) -> Self {
        self.is_regex = yes;
        self
    }

    pub fn with_case_sensitive(mut self, yes: bool) -> Self {
        self.case_sensitive = yes;
        self
    }

    pub fn with_whole_word(mut self, yes: bool) -> Self {
        self.whole_word = yes;
        self
    }
}

fn build(needle: &str, options: SearchOptions) -> Result<Regex, String> {
    let pattern = if options.is_regex {
        needle.to_string()
    } else {
        regex::escape(needle)
    };
    RegexBuilder::new(&pattern)
        .case_insensitive(!options.case_sensitive)
        .multi_line(true)
        .build()
        .map_err(|err| format!("正则表达式无效：{err}"))
}

/// 找出全部匹配（带选项）。
pub fn find_all_with(
    haystack: &str,
    needle: &str,
    options: SearchOptions,
) -> Result<Vec<Match>, String> {
    if needle.is_empty() {
        return Ok(Vec::new());
    }
    let regex = build(needle, options)?;
    let mut found: Vec<Match> = Vec::new();
    for m in regex.find_iter(haystack) {
        let hit = Match {
            start: m.start(),
            end: m.end(),
        };
        // 全字匹配：Rust 的 regex 没有 lookaround（`\b` 对中文也不可靠），
        // 这里在命中后检查前后字符是不是"同类字符"，与 VNote 的 WholeWordOnly 等价
        if options.whole_word && !is_whole_word(haystack, hit) {
            continue;
        }
        found.push(hit);
    }
    Ok(found)
}

/// 命中两侧是否都是词边界（字母/数字/下划线视为词内字符）。
fn is_whole_word(haystack: &str, hit: Match) -> bool {
    fn wordish(ch: char) -> bool {
        ch.is_alphanumeric() || ch == '_'
    }
    let before = haystack[..hit.start].chars().next_back();
    let after = haystack[hit.end..].chars().next();
    !before.is_some_and(wordish) && !after.is_some_and(wordish)
}

/// 找出全部匹配（默认选项：非正则、忽略大小写）。
pub fn find_all(haystack: &str, needle: &str, is_regex: bool) -> Result<Vec<Match>, String> {
    find_all_with(haystack, needle, SearchOptions::default().with_regex(is_regex))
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
    // 偏移可能来自改动前的文本，先贴到字符边界再切（见 floor_char_boundary）
    let start = floor_char_boundary(text, m.start);
    let end = floor_char_boundary(text, m.end).max(start);
    let mut out = String::with_capacity(text.len() + replacement.len());
    out.push_str(&text[..start]);
    out.push_str(replacement);
    out.push_str(&text[end..]);
    Some(out)
}

/// 替换全部匹配。
pub fn replace_all(text: &str, needle: &str, is_regex: bool, replacement: &str) -> Result<String, String> {
    replace_all_with(
        text,
        needle,
        SearchOptions::default().with_regex(is_regex),
        replacement,
    )
}

/// 替换全部匹配（带选项）。
pub fn replace_all_with(
    text: &str,
    needle: &str,
    options: SearchOptions,
    replacement: &str,
) -> Result<String, String> {
    if needle.is_empty() {
        return Ok(text.to_string());
    }
    let regex = build(needle, options)?;
    Ok(regex.replace_all(text, replacement).into_owned())
}

/// 把字节偏移向下取到字符边界。
///
/// 查找结果里的偏移是在**某一时刻的文本**上算出来的；用户随后编辑正文，
/// 这些偏移就可能落在多字节字符（中文、emoji）中间，直接拿去切片会 panic。
/// 这里统一向下对齐到边界，宁可选区差一个字符，也不能让程序崩掉。
pub fn floor_char_boundary(text: &str, byte: usize) -> usize {
    if byte >= text.len() {
        return text.len();
    }
    let mut at = byte;
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// 把字节偏移换算成字符偏移（egui 的 TextEdit 用字符下标）。
pub fn byte_to_char(text: &str, byte: usize) -> usize {
    let at = floor_char_boundary(text, byte);
    text[..at].chars().count()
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
    fn stale_offsets_in_cjk_text_do_not_panic() {
        // 模拟：匹配是在 "中文（括号）" 上算的，之后文本被改动，偏移落到多字节字符中间
        let text = "中文（括号）";
        let stale = 7; // 落在 '（' 的 3 字节里
        assert!(!text.is_char_boundary(stale));
        let ch = byte_to_char(text, stale);
        assert_eq!(ch, 2, "应向下对齐到 '（' 之前");
        // 替换也不能崩
        let matches = [Match { start: stale, end: stale + 1 }];
        assert!(replace_at(text, &matches, 0, "X").is_some());
    }

    #[test]
    fn char_byte_roundtrip_matches_for_ascii() {
        let text = "hello world";
        for ch in 0..text.chars().count() {
            assert_eq!(byte_to_char(text, char_to_byte(text, ch)), ch);
        }
    }

    #[test]
    fn reports_bad_regex() {
        assert!(find_all("abc", "([a-z", true).is_err());
    }
}

#[cfg(test)]
mod option_tests {
    use super::*;

    #[test]
    fn case_sensitive_option() {
        let text = "Foo foo FOO";
        let loose = find_all_with(text, "foo", SearchOptions::default()).unwrap();
        assert_eq!(loose.len(), 3, "默认忽略大小写");
        let strict = find_all_with(
            text,
            "foo",
            SearchOptions::default().with_case_sensitive(true),
        )
        .unwrap();
        assert_eq!(strict.len(), 1, "区分大小写后只命中一处");
    }

    #[test]
    fn whole_word_option() {
        let text = "cat category cat_ cats cat";
        let plain = find_all_with(text, "cat", SearchOptions::default()).unwrap();
        assert_eq!(plain.len(), 5, "不全字时全部命中");
        let whole = find_all_with(text, "cat", SearchOptions::default().with_whole_word(true))
            .unwrap();
        assert_eq!(whole.len(), 2, "全字匹配只认独立的 cat: {}", whole.len());
    }

    #[test]
    fn whole_word_works_for_cjk() {
        let text = "公式公式化算式";
        let whole = find_all_with(
            text,
            "公式",
            SearchOptions::default().with_whole_word(true),
        )
        .unwrap();
        assert!(whole.is_empty(), "中文里'公式'是'公式化'的前缀，全字匹配不应命中");
    }

    #[test]
    fn regex_option_still_works() {
        let text = "a1 b22 c333";
        let found = find_all_with(text, r"\d{2,}", SearchOptions::default().with_regex(true))
            .unwrap();
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn replace_all_respects_options() {
        let text = "Foo foo";
        let out = replace_all_with(
            text,
            "foo",
            SearchOptions::default().with_case_sensitive(true),
            "bar",
        )
        .unwrap();
        assert_eq!(out, "Foo bar");
    }
}
