//! 热词与场景词库（纯本地，无网络）。
//!
//! 用户热词存于 `<user_data_dir>/hotwords.txt`，每行：
//! `词条<TAB>编码<TAB>权重[<TAB>场景]`。场景为空或 `all` 时对所有场景生效。
//! 内置场景词只补充少量常用词，不联网、不上传。

use crate::config::{user_data_dir, SCENE_OPTIONS};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub text: String,
    pub code: String,
    pub weight: i32,
    pub scene: String,
}

const BUILTIN: &[(&str, &str, i32, &str)] = &[
    ("你好", "nihao", 6, "general"),
    ("谢谢", "xiexie", 5, "general"),
    ("可以", "keyi", 4, "general"),
    ("怎么办", "zenmeban", 3, "general"),
    ("会议", "huiyi", 8, "office"),
    ("报销", "baoxiao", 7, "office"),
    ("项目", "xiangmu", 7, "office"),
    ("周报", "zhoubao", 6, "office"),
    ("需求", "xuqiu", 6, "office"),
    ("编译", "bianyi", 8, "dev"),
    ("部署", "bushu", 8, "dev"),
    ("调试", "tiaoshi", 7, "dev"),
    ("提交", "tijiao", 6, "dev"),
    ("分支", "fenzhi", 6, "dev"),
    ("收到", "shoudao", 8, "chat"),
    ("晚安", "wanan", 6, "chat"),
    ("在吗", "zaima", 6, "chat"),
    ("哈哈哈", "hahaha", 5, "chat"),
    ("队友", "duiyou", 8, "game"),
    ("开黑", "kaihei", 7, "game"),
    ("上分", "shangfen", 7, "game"),
    ("团战", "tuanzhan", 6, "game"),
];

pub fn user_path() -> PathBuf {
    user_data_dir().join("hotwords.txt")
}

pub fn builtin_entries() -> Vec<Entry> {
    BUILTIN
        .iter()
        .map(|&(text, code, weight, scene)| Entry {
            text: text.to_string(),
            code: code.to_string(),
            weight,
            scene: scene.to_string(),
        })
        .collect()
}

pub fn parse_line(line: &str) -> Option<Entry> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut parts = line.split('\t');
    let text = parts.next()?.trim();
    let code = parts.next()?.trim().to_ascii_lowercase();
    if text.is_empty()
        || code.is_empty()
        || code.len() > 32
        || !code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '\'' || c == '-' || c == '_')
    {
        return None;
    }
    let weight = parts
        .next()
        .and_then(|w| w.trim().parse::<i32>().ok())
        .unwrap_or(5)
        .clamp(1, 1000);
    let scene = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    Some(Entry {
        text: text.to_string(),
        code,
        weight,
        scene,
    })
}

pub fn parse_file(text: &str) -> Vec<Entry> {
    text.lines().filter_map(parse_line).collect()
}

fn cache() -> &'static Mutex<Option<(SystemTime, Vec<Entry>)>> {
    static CACHE: std::sync::OnceLock<Mutex<Option<(SystemTime, Vec<Entry>)>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

pub fn load_user() -> Vec<Entry> {
    let path = user_path();
    let mtime = fs::metadata(&path)
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH);
    if let Ok(guard) = cache().lock() {
        if let Some((t, entries)) = guard.as_ref() {
            if *t == mtime {
                return entries.clone();
            }
        }
    }
    let entries = fs::read_to_string(&path)
        .map(|s| parse_file(&s))
        .unwrap_or_default();
    if let Ok(mut guard) = cache().lock() {
        *guard = Some((mtime, entries.clone()));
    }
    entries
}

pub fn write_user(entries: &[Entry]) -> std::io::Result<()> {
    let path = user_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut out = String::from("# 迅音热词：词条<TAB>编码<TAB>权重<TAB>场景(留空=所有场景)\n");
    for e in entries {
        let code: String = e
            .code
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '\'' || *c == '-' || *c == '_')
            .collect::<String>()
            .to_ascii_lowercase();
        let scene: String = e
            .scene
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect::<String>()
            .to_ascii_lowercase();
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\n",
            e.text.replace(['\t', '\n', '\r'], " "),
            code,
            e.weight.clamp(1, 1000),
            scene
        ));
    }
    let tmp = path.with_extension("txt.tmp");
    fs::write(&tmp, out)?;
    fs::rename(&tmp, &path)?;
    if let Ok(mut guard) = cache().lock() {
        *guard = None;
    }
    Ok(())
}

pub fn scene_label(scene: &str) -> &str {
    SCENE_OPTIONS
        .iter()
        .find(|(id, _)| *id == scene)
        .map(|(_, label)| *label)
        .unwrap_or("通用")
}

/// 找出与当前输入前缀匹配的热词候选。返回 `(词条, 注释)`，按权重降序。
pub fn matching_entries(
    input: &str,
    scene: &str,
    include_scene: bool,
    user_entries: &[Entry],
    limit: usize,
) -> Vec<(String, String)> {
    let input = input.trim().to_ascii_lowercase();
    if input.len() < 2 || limit == 0 {
        return Vec::new();
    }
    let scene = if scene.is_empty() { "general" } else { scene };
    let mut all: Vec<&Entry> = Vec::new();
    // 内置词按调用方传入的静态表临时构造（调用量很小，无需缓存）
    let builtin: Vec<Entry> = BUILTIN
        .iter()
        .map(|&(text, code, weight, sc)| Entry {
            text: text.to_string(),
            code: code.to_string(),
            weight,
            scene: sc.to_string(),
        })
        .collect();
    for e in &builtin {
        let global = e.scene == "general" || e.scene == "all" || e.scene.is_empty();
        if global || (include_scene && e.scene == scene) {
            all.push(e);
        }
    }
    for e in user_entries {
        let global = e.scene.is_empty() || e.scene == "all" || e.scene == "general";
        if global || (include_scene && e.scene == scene) {
            all.push(e);
        }
    }
    let mut hits: Vec<(&Entry, i32)> = all
        .into_iter()
        .filter(|e| e.code.starts_with(&input))
        .map(|e| {
            let exact = if e.code == input { 8 } else { 0 };
            (e, e.weight + exact)
        })
        .collect();
    hits.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.code.len().cmp(&b.0.code.len()))
            .then_with(|| a.0.text.cmp(&b.0.text))
    });
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (e, _) in hits {
        if !seen.insert(e.text.clone()) {
            continue;
        }
        let comment = if e.scene.is_empty() || e.scene == "all" || e.scene == "general" {
            "热词".to_string()
        } else {
            format!("热词·{}", scene_label(&e.scene))
        };
        out.push((e.text.clone(), comment));
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// 服务/设置中心通用的查询入口。
pub fn matching(input: &str, scene: &str, include_scene: bool, limit: usize) -> Vec<(String, String)> {
    let user = load_user();
    matching_entries(input, scene, include_scene, &user, limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_scene_filter() {
        let entries = parse_file("迅音输入\txunyin\t9\tdev\n# c\n通用词\tty\t3\n");
        assert_eq!(entries.len(), 2);
        let hits = matching_entries("xun", "dev", true, &entries, 5);
        assert_eq!(hits[0].0, "迅音输入");
        assert!(hits[0].1.contains("开发"));
        let hits_chat = matching_entries("xun", "chat", true, &entries, 5);
        assert!(hits_chat.is_empty());
        assert!(matching_entries("x", "dev", true, &entries, 5).is_empty());
        let general = matching_entries("t", "dev", true, &entries, 5);
        assert!(general.is_empty());
        let user_global = matching_entries("通用", "dev", true, &[], 5);
        assert!(user_global.is_empty());
    }

    #[test]
    fn builtin_scene_words_match_prefix() {
        let hits = matching_entries("huiy", "office", true, &[], 3);
        assert_eq!(hits[0].0, "会议");
        let hits_general = matching_entries("huiy", "general", true, &[], 3);
        assert!(hits_general.is_empty(), "场景热词只在对应场景出现");
        let hits_off = matching_entries("huiy", "office", false, &[], 3);
        assert!(hits_off.is_empty());
    }
}
