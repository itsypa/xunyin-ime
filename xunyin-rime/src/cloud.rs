//! 隐私默认关闭的云端能力：仅支持显式开启后的 HTTPS 热词清单拉取。
//!
//! 所有入口都会检查 `config.cloud.enabled` 与细项开关；默认配置下不会发起
//! 任何网络请求。仅接受 `https://`，限制响应大小，不携带本机词库/统计信息。

use crate::config;
use crate::hotwords::{self, Entry};
use std::ffi::c_void;

const MAX_RESPONSE: usize = 256 * 1024;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct UrlParts {
    host: String,
    port: u16,
    path: String,
}

fn parse_https_url(url: &str) -> Result<UrlParts, String> {
    let url = url.trim();
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| "仅支持 https:// 地址".to_string())?;
    if rest.is_empty() || rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("URL 无效".into());
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err("URL 主机无效".into());
    }
    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        if h.contains(':') {
            return Err("不支持带端口的 IPv6 地址".into());
        }
        let port = p.parse::<u16>().map_err(|_| "URL 端口无效".to_string())?;
        (h.to_string(), port)
    } else {
        (authority.to_string(), 443u16)
    };
    if host.is_empty() {
        return Err("URL 主机为空".into());
    }
    Ok(UrlParts {
        host,
        port,
        path: path.to_string(),
    })
}

/// 发起一次受限 HTTPS GET，返回 UTF-8 文本。
pub fn fetch_text(url: &str, max_bytes: usize) -> Result<String, String> {
    let parts = parse_https_url(url)?;
    use windows_sys::Win32::Networking::WinHttp::*;
    unsafe {
        let agent = wide("XunyinIme/0.1");
        let session = WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        );
        if session.is_null() {
            return Err("WinHTTP 初始化失败".into());
        }
        let _ = WinHttpSetTimeouts(session, 5000, 5000, 5000, 10000);
        let host_w = wide(&parts.host);
        let connect = WinHttpConnect(session, host_w.as_ptr(), parts.port, 0);
        if connect.is_null() {
            WinHttpCloseHandle(session);
            return Err("无法连接云端主机".into());
        }
        let verb = wide("GET");
        let path_w = wide(&parts.path);
        let req = WinHttpOpenRequest(
            connect,
            verb.as_ptr(),
            path_w.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if req.is_null() {
            WinHttpCloseHandle(connect);
            WinHttpCloseHandle(session);
            return Err("创建 HTTPS 请求失败".into());
        }
        // 禁止从 HTTPS 重定向到 HTTP，避免被降级窃听。
        let policy: u32 = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP;
        let policy_ok = WinHttpSetOption(
            req,
            WINHTTP_OPTION_REDIRECT_POLICY,
            &policy as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        if policy_ok == 0 {
            WinHttpCloseHandle(req);
            WinHttpCloseHandle(connect);
            WinHttpCloseHandle(session);
            return Err("无法设置 HTTPS 安全策略".into());
        }
        let ok = WinHttpSendRequest(req, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0);
        if ok == 0 || WinHttpReceiveResponse(req, std::ptr::null_mut()) == 0 {
            WinHttpCloseHandle(req);
            WinHttpCloseHandle(connect);
            WinHttpCloseHandle(session);
            return Err("云端请求失败".into());
        }
        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        let mut index: u32 = 0;
        let _ = WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            std::ptr::null(),
            &mut status as *mut u32 as *mut c_void,
            &mut status_len,
            &mut index,
        );
        if status != 200 {
            WinHttpCloseHandle(req);
            WinHttpCloseHandle(connect);
            WinHttpCloseHandle(session);
            return Err(format!("云端返回状态 {status}"));
        }
        let cap = max_bytes.min(MAX_RESPONSE);
        let mut data: Vec<u8> = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            let mut read: u32 = 0;
            let r = WinHttpReadData(req, buf.as_mut_ptr() as *mut c_void, buf.len() as u32, &mut read);
            if r == 0 {
                WinHttpCloseHandle(req);
                WinHttpCloseHandle(connect);
                WinHttpCloseHandle(session);
                return Err("读取云端响应失败".into());
            }
            if read == 0 {
                break;
            }
            if data.len() + read as usize > cap {
                WinHttpCloseHandle(req);
                WinHttpCloseHandle(connect);
                WinHttpCloseHandle(session);
                return Err("云端响应超过大小限制".into());
            }
            data.extend_from_slice(&buf[..read as usize]);
        }
        WinHttpCloseHandle(req);
        WinHttpCloseHandle(connect);
        WinHttpCloseHandle(session);
        String::from_utf8(data).map_err(|_| "云端响应不是有效 UTF-8".into())
    }
}

/// 解析云端热词文本：TAB 文本行，或 JSON 数组/`{"hotwords":[...]}`。
pub fn parse_payload(text: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = hotwords::parse_file(text)
        .into_iter()
        .filter(|e| {
            let text_ok = !e.text.is_empty()
                && e.text.chars().count() <= 64
                && !e.text.chars().any(|c| c.is_control());
            let code_ok = !e.code.is_empty()
                && e.code.len() <= 32
                && e.code
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '\'' || c == '-' || c == '_');
            let scene_ok = e.scene.is_empty()
                || e.scene == "general"
                || e.scene == "all"
                || crate::config::SCENE_OPTIONS.iter().any(|(id, _)| *id == e.scene);
            text_ok && code_ok && scene_ok
        })
        .collect();
    if !entries.is_empty() {
        return entries;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return entries;
    };
    let arr = value
        .as_array()
        .or_else(|| value.get("hotwords").and_then(|v| v.as_array()));
    if let Some(arr) = arr {
        for item in arr {
            let text = item.get("text").and_then(|v| v.as_str()).unwrap_or("").trim();
            let code = item
                .get("code")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            // 云端内容是外部输入：拒绝控制字符、超长词条与异常编码，避免污染热词文件。
            if text.is_empty()
                || text.chars().count() > 64
                || text.chars().any(|c| c.is_control())
                || code.is_empty()
                || code.len() > 32
                || !code
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '\'' || c == '-' || c == '_')
            {
                continue;
            }
            let weight = item
                .get("weight")
                .and_then(|v| v.as_i64())
                .unwrap_or(5)
                .clamp(1, 1000) as i32;
            let scene = item.get("scene").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
            let scene_ok = scene.is_empty()
                || scene == "general"
                || scene == "all"
                || crate::config::SCENE_OPTIONS.iter().any(|(id, _)| *id == scene);
            if !scene_ok {
                continue;
            }
            entries.push(Entry {
                text: text.to_string(),
                code,
                weight,
                scene,
            });
        }
    }
    entries
}

/// 合并热词：同词条+编码覆盖，限制总量，返回新增/更新条数。
pub fn merge_entries(existing: &mut Vec<Entry>, fetched: Vec<Entry>) -> usize {
    let mut changed = 0;
    for e in fetched {
        if let Some(cur) = existing
            .iter_mut()
            .find(|x| x.text == e.text && x.code == e.code)
        {
            if cur.weight != e.weight || cur.scene != e.scene {
                *cur = e;
                changed += 1;
            }
        } else {
            if existing.len() < 2000 {
                existing.push(e);
                changed += 1;
            }
        }
    }
    changed
}

/// 显式触发的云端热词拉取（默认关闭时直接拒绝，不触网）。
pub fn pull_hotwords() -> Result<String, String> {
    let cfg = config::load_config();
    if !cfg.cloud.enabled {
        return Err("云端能力未启用（默认关闭）".into());
    }
    if !cfg.cloud.pull_hotwords {
        return Err("云端热词拉取未启用".into());
    }
    let url = cfg.cloud.hotwords_url.trim();
    if url.is_empty() {
        return Err("未配置云端热词地址".into());
    }
    let text = fetch_text(url, MAX_RESPONSE)?;
    let fetched = parse_payload(&text);
    if fetched.is_empty() {
        return Err("云端热词清单为空或格式不正确".into());
    }
    let mut user = hotwords::load_user();
    let changed = merge_entries(&mut user, fetched);
    hotwords::write_user(&user).map_err(|e| format!("保存云端热词失败：{e}"))?;
    Ok(format!("已合并 {changed} 条云端热词"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_must_be_https() {
        assert!(parse_https_url("http://example.com/x").is_err());
        assert!(parse_https_url("https://example.com/list.txt").is_ok());
        assert!(parse_https_url("https://example.com").is_ok());
        assert!(parse_https_url("https://user@example.com/").is_err());
        let u = parse_https_url("https://example.com:8443/a/b").unwrap();
        assert_eq!(u.host, "example.com");
        assert_eq!(u.port, 8443);
        assert_eq!(u.path, "/a/b");
    }

    #[test]
    fn payload_and_merge() {
        let from_tab = parse_payload("迅音\txunyin\t9\tdev\n");
        assert_eq!(from_tab.len(), 1);
        let from_json = parse_payload(r#"{"hotwords":[{"text":"甲","code":"JIA","weight":7}]}"#);
        assert_eq!(from_json[0].code, "jia");
        let mut existing = vec![Entry { text: "甲".into(), code: "jia".into(), weight: 1, scene: "".into() }];
        let n = merge_entries(&mut existing, from_json);
        assert_eq!(n, 1);
        assert_eq!(existing[0].weight, 7);
        // 外部清单的异常编码/场景被拒绝，权重被夹到合法范围
        let bad = parse_payload(
            r#"[{"text":"坏","code":"x\ty"},{"text":"坏2","code":"ok","scene":"bogus"},{"text":"好","code":"HAO","weight":99999,"scene":"office"}]"#,
        );
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].code, "hao");
        assert_eq!(bad[0].weight, 1000);
        assert_eq!(bad[0].scene, "office");
    }
}
