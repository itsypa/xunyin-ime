//! 方案清单维护：让「把新方案文件拷进来 + 重新部署」就能用（对标小狼毫）。
//!
//! Rime 只认 `default.yaml` / `default.custom.yaml` 里 `schema_list` 列出的方案；
//! 光把 `<id>.schema.yaml` 放进数据目录不会出现在方案列表里。小狼毫是靠部署
//! 界面让用户勾选，我们这里直接自动收录：重新部署时扫描共享目录与用户目录下的
//! 所有 `*.schema.yaml`，把还没在清单里的方案追加进去。

use std::path::Path;

/// 单个方案的信息。
#[derive(Debug, Clone)]
pub struct SchemaInfo {
    pub id: String,
    pub name: String,
}

/// 扫描目录里的 `*.schema.yaml`（只读头部若干行取 `schema_id` / `name`）。
fn scan_dir(dir: &Path, out: &mut Vec<SchemaInfo>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<std::path::PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .map(|n| {
                        let n = n.to_string_lossy();
                        n.ends_with(".schema.yaml") && !n.ends_with(".custom.yaml")
                    })
                    .unwrap_or(false)
        })
        .collect();
    files.sort();
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else {
            continue;
        };
        let mut id: Option<String> = None;
        let mut name: Option<String> = None;
        for line in text.lines().take(80) {
            let t = line.trim();
            if id.is_none() {
                if let Some(v) = t.strip_prefix("schema_id:") {
                    let v = v.trim().trim_matches('"').trim_matches('\'');
                    if !v.is_empty() {
                        id = Some(v.to_string());
                    }
                }
            }
            if name.is_none() {
                if let Some(v) = t.strip_prefix("name:") {
                    let v = v.trim().trim_matches('"').trim_matches('\'');
                    if !v.is_empty() {
                        name = Some(v.to_string());
                    }
                }
            }
            if id.is_some() && name.is_some() {
                break;
            }
        }
        // 头部没写 schema_id 时退回文件名（`<id>.schema.yaml`）
        let id = id.or_else(|| {
            f.file_name()
                .map(|n| n.to_string_lossy().trim_end_matches(".schema.yaml").to_string())
        });
        let Some(id) = id.filter(|s| !s.is_empty()) else {
            continue;
        };
        if out.iter().any(|s| s.id == id) {
            continue;
        }
        out.push(SchemaInfo {
            id: id.clone(),
            name: name.unwrap_or(id),
        });
    }
}

/// 扫描共享目录 + 用户目录下已安装的方案（共享目录里的排在前面）。
pub fn discover(shared: &Path, user: &Path) -> Vec<SchemaInfo> {
    let mut out = Vec::new();
    scan_dir(shared, &mut out);
    scan_dir(user, &mut out);
    out
}

/// 把 `default.custom.yaml` 里已有的 schema_list 顺序取出来。
fn existing_order(user: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(user.join("default.custom.yaml")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("- schema:") {
            let v = v.trim().trim_matches('"').trim_matches('\'');
            if !v.is_empty() && !out.iter().any(|x: &String| x == v) {
                out.push(v.to_string());
            }
        }
    }
    out
}

/// 把 `default.yaml` 里出厂 `schema_list` 的顺序取出来。
///
/// 用户目录还没有 `default.custom.yaml` 时以它为准：随包方案的先后顺序是产品
/// 决定（全拼在前、小鹤在后），不能因为文件名排序把默认方案换成小鹤。
fn packaged_order(shared: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(shared.join("default.yaml")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("- schema:") {
            let v = v.trim().trim_matches('"').trim_matches('\'');
            if !v.is_empty() && !out.iter().any(|x: &String| x == v) {
                out.push(v.to_string());
            }
        }
    }
    out
}

/// 当前“应该出现在方案下拉框里”的完整清单：沿用已保存顺序，新发现的追加在
/// 后面；用户目录还没有清单时按出厂 `default.yaml` 的顺序。
///
/// 设置中心直接用它画下拉框，而不是只问引擎：引擎的方案注册表在完整部署后
/// 才会刷新，升级安装（旧 `default.custom.yaml` 只列了全拼）时会出现“数据目录
/// 里已经有小鹤，但设置里选不到”的假象。
pub fn installed(shared: &Path, user: &Path) -> Vec<SchemaInfo> {
    let found = discover(shared, user);
    ordered_ids(shared, user, &found)
        .into_iter()
        .map(|id| {
            found
                .iter()
                .find(|s| s.id == id)
                .cloned()
                .unwrap_or_else(|| SchemaInfo {
                    name: id.clone(),
                    id,
                })
        })
        .collect()
}

/// 清单顺序：已有顺序 → 出厂顺序（首次）→ 追加新发现的方案。
fn ordered_ids(shared: &Path, user: &Path, found: &[SchemaInfo]) -> Vec<String> {
    let mut ids = existing_order(user);
    if ids.is_empty() {
        ids = packaged_order(shared);
    }
    for s in found {
        if !ids.iter().any(|x| *x == s.id) {
            ids.push(s.id.clone());
        }
    }
    // 一个都没扫到时，至少保住默认方案，别把 schema_list 写空
    if ids.is_empty() {
        ids.push("xunyin_rich".to_string());
    }
    ids
}

/// 重写用户目录的 `default.custom.yaml`：每页候选数 + 收录全部已安装方案。
///
/// 只替换我们自己管理的 `menu/page_size`、`schema_list`（以及带标记的区块），
/// 用户在该文件里写的其他 patch 键保留不动。返回 Ok(true) 表示文件内容有变化。
/// 已有的方案顺序会保留，新发现的追加在后面。
pub fn sync_default_patch(shared: &Path, user: &Path, page_size: u32) -> std::io::Result<bool> {
    let found = discover(shared, user);
    let ids = ordered_ids(shared, user, &found);
    let mut managed = String::from("# >>> xunyin-managed\n");
    managed.push_str(&format!("  menu/page_size: {}\n", page_size.clamp(1, 20)));
    managed.push_str("  schema_list:\n");
    for id in &ids {
        managed.push_str(&format!("    - schema: {id}\n"));
    }
    managed.push_str("# <<< xunyin-managed\n");
    let path = user.join("default.custom.yaml");
    let current = std::fs::read_to_string(&path).unwrap_or_default();
    let base = strip_managed_keys(&current);
    let content = insert_managed_block(&base, &managed);
    if path.exists() && current == content {
        return Ok(false);
    }
    std::fs::create_dir_all(user)?;
    crate::fsutil::write_atomic(&path, content.as_bytes())?;
    Ok(true)
}

/// 去掉旧版本整体生成的 `default.custom.yaml` 中由我们写入的两个键，保留其他键。
fn strip_managed_keys(text: &str) -> String {
    let mut out = String::new();
    let mut inside_managed = false;
    let mut in_schema_list = false;
    for line in text.split_inclusive('\n') {
        let no_nl = line.trim_end_matches(['\r', '\n']);
        let trimmed = no_nl.trim();
        if trimmed == "# >>> xunyin-managed" {
            inside_managed = true;
            continue;
        }
        if trimmed == "# <<< xunyin-managed" {
            inside_managed = false;
            continue;
        }
        if inside_managed {
            continue;
        }
        let indent = no_nl.chars().take_while(|c| *c == ' ').count();
        if indent == 2 && !in_schema_list {
            if trimmed.starts_with("menu/page_size:") {
                continue;
            }
            if trimmed.starts_with("schema_list:") {
                in_schema_list = true;
                continue;
            }
        }
        if in_schema_list {
            if indent > 2 || trimmed.is_empty() {
                continue;
            }
            in_schema_list = false;
        }
        out.push_str(line);
    }
    out
}

fn insert_managed_block(base: &str, managed: &str) -> String {
    let trimmed_end = base.trim_end();
    let has_patch = base
        .lines()
        .any(|l| l.trim_end() == "patch:" && !l.starts_with(' '));
    if !has_patch {
        let mut out = String::new();
        if !trimmed_end.is_empty() {
            out.push_str(trimmed_end);
            out.push('\n');
        }
        out.push_str("patch:\n");
        out.push_str(managed);
        return out;
    }
    let mut out = String::new();
    let mut inserted = false;
    for chunk in base.split_inclusive('\n') {
        out.push_str(chunk);
        if !inserted && chunk.trim_end_matches(['\r', '\n']) == "patch:" {
            if !chunk.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(managed);
            inserted = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> std::path::PathBuf {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_schema(dir: &Path, id: &str, name: &str) {
        std::fs::write(
            dir.join(format!("{id}.schema.yaml")),
            format!("schema:\n  schema_id: {id}\n  name: {name}\n"),
        )
        .unwrap();
    }

    /// 首次部署没有 `default.custom.yaml` 时，必须沿用 `default.yaml` 的出厂顺序：
    /// 全拼在前，小鹤在后。若按文件名扫描排序，小鹤会变成默认方案。
    #[test]
    fn sync_keeps_packaged_schema_order_on_first_deploy() {
        let shared = test_dir("xunyin-schema-order-shared");
        let user = test_dir("xunyin-schema-order-user");
        std::fs::write(
            shared.join("default.yaml"),
            "schema_list:\n  - schema: xunyin_rich\n  - schema: xunyin_flypy\n",
        )
        .unwrap();
        write_schema(&shared, "xunyin_flypy", "小鹤双拼");
        write_schema(&shared, "xunyin_rich", "迅音全拼");

        assert!(sync_default_patch(&shared, &user, 7).unwrap());
        let text = std::fs::read_to_string(user.join("default.custom.yaml")).unwrap();
        let rich = text.find("schema: xunyin_rich").expect("缺 xunyin_rich");
        let flypy = text.find("schema: xunyin_flypy").expect("缺 xunyin_flypy");
        assert!(rich < flypy, "出厂顺序被改成了：\n{text}");
        assert!(text.contains("page_size: 7"));

        // 第二次同步内容一致，不再重写（避免每次启动都触发重新部署）。
        assert!(!sync_default_patch(&shared, &user, 7).unwrap());
    }

    /// 升级安装：旧 `default.custom.yaml` 只列了全拼，数据目录里新增的小鹤
    /// 也要出现在设置下拉框里，且顺序保持全拼在前。
    #[test]
    fn installed_includes_new_schema_despite_stale_user_list() {
        let shared = test_dir("xunyin-schema-installed-shared");
        let user = test_dir("xunyin-schema-installed-user");
        write_schema(&shared, "xunyin_flypy", "小鹤双拼");
        write_schema(&shared, "xunyin_rich", "迅音全拼");
        std::fs::write(
            user.join("default.custom.yaml"),
            "patch:\n  schema_list:\n    - schema: xunyin_rich\n",
        )
        .unwrap();

        let list = installed(&shared, &user);
        let ids: Vec<&str> = list.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, vec!["xunyin_rich", "xunyin_flypy"]);
        assert_eq!(list[1].name, "小鹤双拼");
    }

    /// 用户已经排过序时保留用户顺序，新方案只追加在后面。
    #[test]
    fn sync_appends_new_schema_after_existing_order() {
        let shared = test_dir("xunyin-schema-append-shared");
        let user = test_dir("xunyin-schema-append-user");
        write_schema(&shared, "xunyin_flypy", "小鹤双拼");
        write_schema(&shared, "xunyin_rich", "迅音全拼");
        std::fs::write(
            user.join("default.custom.yaml"),
            "patch:\n  schema_list:\n    - schema: xunyin_flypy\n",
        )
        .unwrap();

        assert!(sync_default_patch(&shared, &user, 9).unwrap());
        let text = std::fs::read_to_string(user.join("default.custom.yaml")).unwrap();
        let flypy = text.find("schema: xunyin_flypy").expect("缺 xunyin_flypy");
        let rich = text.find("schema: xunyin_rich").expect("缺 xunyin_rich");
        assert!(flypy < rich, "用户顺序被改成了：\n{text}");
    }
}
