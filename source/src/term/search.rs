// 终端搜索：对齐 Tabby 的 `terminal.searchOptions{regex, wholeWord, caseSensitive}`。
//
// 命中位置用「字符下标」而不是字节下标：终端渲染、选区、双击选词都按字符格计数。

use regex::RegexBuilder;

/// 搜索选项（Tabby 的三个开关）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub regex: bool,
    pub whole_word: bool,
    pub case_sensitive: bool,
}

/// 单次搜索的命中上限，避免在超大回滚区里被病态模式拖住。
const MAX_MATCHES: usize = 20_000;

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn chars_equal(a: char, b: char, case_sensitive: bool) -> bool {
    if case_sensitive {
        a == b
    } else {
        a == b || a.to_lowercase().eq(b.to_lowercase())
    }
}

/// 表达式是否可用（非法正则要让界面标红，而不是悄悄当字面量）。
pub fn query_is_valid(query: &str, opt: &SearchOptions) -> bool {
    if query.is_empty() {
        return true;
    }
    if !opt.regex {
        return true;
    }
    let pat = if opt.whole_word { format!("(?:{query})") } else { query.to_string() };
    RegexBuilder::new(&pat).case_insensitive(!opt.case_sensitive).build().is_ok()
}

/// 在 (行号, 文本) 里找全部命中，返回 (行号, 起始字符, 结束字符)。
///
/// 行号是网格的绝对行：负数表示屏幕内、非负表示回滚区（与 `Grid::text_lines` 一致）。
pub fn find_matches(lines: &[(i32, String)], query: &str, opt: &SearchOptions) -> Vec<(i32, usize, usize)> {
    let mut out: Vec<(i32, usize, usize)> = Vec::new();
    if query.is_empty() {
        return out;
    }
    if opt.regex {
        let pat = if opt.whole_word { format!("(?:{query})") } else { query.to_string() };
        let re = match RegexBuilder::new(&pat).case_insensitive(!opt.case_sensitive).build() {
            Ok(re) => re,
            // 非法正则：交给 query_is_valid 去提示，这里不产生命中
            Err(_) => return out,
        };
        for (row, text) in lines {
            // 字节偏移 → 字符偏移（regex 给的是字节下标，界面要字符下标）
            let mut map = vec![0usize; text.len() + 1];
            let mut ci = 0usize;
            for (b, _) in text.char_indices() {
                map[b] = ci;
                ci += 1;
            }
            map[text.len()] = ci;
            for b in 1..text.len() {
                if !text.is_char_boundary(b) {
                    map[b] = map[b - 1];
                }
            }
            let mut it = re.find_iter(text);
            while let Some(m) = it.next() {
                let (a, z) = (map[m.start()], map[m.end()]);
                if opt.whole_word {
                    let before = if a == 0 { None } else { text.chars().nth(a - 1) };
                    let after = text.chars().nth(z);
                    if matches!(before, Some(c) if is_word_char(c)) || matches!(after, Some(c) if is_word_char(c)) {
                        continue;
                    }
                }
                if m.end() > m.start() {
                    out.push((*row, a, z));
                    if out.len() >= MAX_MATCHES {
                        return out;
                    }
                }
            }
        }
        return out;
    }

    let needle: Vec<char> = query.chars().collect();
    for (row, text) in lines {
        let hay: Vec<char> = text.chars().collect();
        if hay.len() < needle.len() {
            continue;
        }
        let mut i = 0usize;
        while i + needle.len() <= hay.len() {
            let hit = hay[i..i + needle.len()]
                .iter()
                .zip(needle.iter())
                .all(|(a, b)| chars_equal(*a, *b, opt.case_sensitive));
            if hit {
                let ok = !opt.whole_word
                    || (i == 0 || !is_word_char(hay[i - 1]))
                        && (i + needle.len() == hay.len() || !is_word_char(hay[i + needle.len()]));
                if ok {
                    out.push((*row, i, i + needle.len()));
                    if out.len() >= MAX_MATCHES {
                        return out;
                    }
                }
            }
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests;
