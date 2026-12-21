//! 长句输入辅助：受控纠错变体。
//!
//! 这里只生成**额外查询**用的拼音串，绝不替换用户原始输入；原始输入始终
//! 作为第一选择留在 Rime 主会话里，纠错候选只作为叠加候选提示。

/// 把拼音里连续 3 个及以上重复字母折叠一次（`niiihao` → `nihao`）。
///
/// 两个相同字母常是合法跨音节拼写（如 `xianning` 的 `nn`），不能折叠。
pub fn collapse_repeats(input: &str) -> String {
    let chars: Vec<char> = input
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let mut out = String::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        let mut j = i + 1;
        while j < chars.len() && chars[j] == ch {
            j += 1;
        }
        if j - i >= 3 && ch.is_ascii_alphabetic() {
            out.push(ch);
        } else {
            for _ in i..j {
                out.push(ch);
            }
        }
        i = j;
    }
    out
}

/// 末尾 `gn` 误序修正：`shagn` → `shang`、`degn` → `deng`、`zhogn` → `zhong`。
/// 只改末尾这一处，中间字母一律不动，避免把合法拼写改成别的读音。
fn fix_trailing_gn(s: &str) -> String {
    if s.len() >= 4 && s.ends_with("gn") {
        let mut fixed = s.to_string();
        let n = fixed.len() - 2;
        fixed.replace_range(n.., "ng");
        fixed
    } else {
        s.to_string()
    }
}

/// 生成受控的纠错输入变体（去重、去空格后若与原文不同则给出）。
/// 多个修正可以叠加：重复字母折叠后再修末尾 `gn` 误序，例如
/// `niiihaonign` → `nihaonign` → `nihaoning`。
pub fn correction_variants(input: &str) -> Vec<String> {
    let raw: String = input
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    if raw.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    {
        let mut push = |s: String| {
            if !s.is_empty() && s != raw && !out.contains(&s) {
                out.push(s);
            }
        };
        let collapsed = collapse_repeats(&raw);
        // 先把「重复字母」修掉，再在此基础上修末尾误序，让两类错误可以叠加处理
        let collapsed_then_fixed = fix_trailing_gn(&collapsed);
        if collapsed != raw {
            push(collapsed.clone());
        }
        if collapsed_then_fixed != collapsed {
            push(collapsed_then_fixed);
        }
        if collapsed != raw {
            // 原文本身末尾就是 gn 误序、且重复折叠版已另给时，也保留直接的末位修正
            let raw_fixed = fix_trailing_gn(&raw);
            if raw_fixed != raw {
                push(raw_fixed);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_collapse() {
        assert_eq!(collapse_repeats("niiihao"), "nihao");
        assert_eq!(collapse_repeats("ni hao"), "nihao");
        assert_eq!(collapse_repeats("xianning"), "xianning");
        assert_eq!(correction_variants("niiihao"), vec!["nihao"]);
        assert!(correction_variants("nihao").is_empty());
    }

    #[test]
    fn suffix_typo_fix_is_additive() {
        // 末尾 gn 误序覆盖全部鼻韵母（不再只限 ing）
        assert_eq!(correction_variants("shagn"), vec!["shang"]);
        assert_eq!(correction_variants("degn"), vec!["deng"]);
        assert_eq!(correction_variants("zhogn"), vec!["zhong"]);
        let v = correction_variants("nianign");
        assert!(!v.is_empty());
        assert!(v.iter().all(|s| s != "nianign"));
        // 重复字母 + 末尾误序可以叠加
        let stacked = correction_variants("niiihaonign");
        assert_eq!(stacked[0], "nihaonign");
        assert_eq!(stacked[1], "nihaoning");
        assert!(stacked.contains(&"niiihaoning".to_string()));
        // 没有误序时不产生变体
        assert!(correction_variants("shang").is_empty());
    }
}
