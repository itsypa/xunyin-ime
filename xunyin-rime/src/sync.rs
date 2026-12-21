//! 端到端加密同步（本地文件夹 / 网盘目录）。
//!
//! 安全约束：
//! * 默认关闭（`XunyinConfig::sync.enabled == false`），关闭时任何写盘/读取都拒绝；
//! * 口令绝不写入 config.json 或同步包明文；
//! * 同步包用 PBKDF2-HMAC-SHA256 派生 256-bit 密钥，AES-256-GCM 加密并认证头部；
//! * 只同步配置、自定义短语、热词、联想词，不同步统计、日志、缓存与皮肤二进制；
//! * 导入时保留本机的 `sync` 配置，不让另一台设备的本地路径覆盖本机。

use crate::config::{self, XunyinConfig};
use crate::hotwords;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::path::PathBuf;

const MAGIC: &[u8; 8] = b"XYSYNC02";
const MAGIC_V1: &[u8; 8] = b"XYSYNC01";
const ITERS_LEN: usize = 4;
const MAX_KDF_ITERS: u32 = 5_000_000;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const KDF_ITERS: u32 = 100_000;
const BUNDLE_VERSION: u32 = 1;
/// 同步包大小上限：防止网盘目录里被塞入超大文件导致读爆内存。
const MAX_BUNDLE_BYTES: usize = 8 * 1024 * 1024;

type HmacSha256 = Hmac<Sha256>;

/// 同步包内容（加密前的明文）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SyncBundle {
    pub version: u32,
    pub exported_at: u64,
    pub device: String,
    pub config: XunyinConfig,
    pub custom_phrase: String,
    pub hotwords: String,
    pub assoc: String,
}

/// PBKDF2-HMAC-SHA256（单块 32 字节）。
pub fn pbkdf2_sha256(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(password).expect("hmac accepts any key");
    mac.update(salt);
    mac.update(&[0, 0, 0, 1]);
    let mut u = mac.finalize().into_bytes();
    let mut out = u;
    for _ in 1..iterations.max(1) {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(password).expect("hmac accepts any key");
        mac.update(&u);
        u = mac.finalize().into_bytes();
        for (a, b) in out.iter_mut().zip(u.iter()) {
            *a ^= *b;
        }
    }
    out.into()
}

fn random_bytes(buf: &mut [u8]) -> Result<(), String> {
    getrandom::getrandom(buf).map_err(|e| format!("系统随机数失败：{e}"))
}

/// 加密并编码为自描述文件：`magic(8) | iters(4 BE) | salt(16) | nonce(12) | ciphertext`。
/// 头部（magic+salt+nonce）作为 AAD，篡改头部会导致解密认证失败。
fn seal_with(
    password: &str,
    plaintext: &[u8],
    salt: &[u8; SALT_LEN],
    nonce: &[u8; NONCE_LEN],
    iterations: u32,
) -> Result<Vec<u8>, String> {
    if password.is_empty() {
        return Err("同步口令不能为空".into());
    }
    let key = pbkdf2_sha256(password.as_bytes(), salt, iterations);
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| format!("密钥初始化失败：{e}"))?;
    let mut header = Vec::with_capacity(MAGIC.len() + ITERS_LEN + SALT_LEN + NONCE_LEN);
    header.extend_from_slice(MAGIC);
    header.extend_from_slice(&iterations.to_be_bytes());
    header.extend_from_slice(salt);
    header.extend_from_slice(nonce);
    let ct = cipher
        .encrypt(Nonce::from_slice(nonce), Payload { msg: plaintext, aad: &header })
        .map_err(|_| "加密失败".to_string())?;
    let mut out = header;
    out.extend_from_slice(&ct);
    Ok(out)
}

fn open_with(password: &str, data: &[u8]) -> Result<(Vec<u8>, u32), String> {
    if password.is_empty() {
        return Err("同步口令不能为空".into());
    }
    if data.len() < MAGIC.len() {
        return Err("同步包格式不正确".into());
    }
    let (iters, header_len) = if &data[..MAGIC.len()] == MAGIC {
        if data.len() < MAGIC.len() + ITERS_LEN {
            return Err("同步包头部损坏".into());
        }
        let iters = u32::from_be_bytes([
            data[MAGIC.len()],
            data[MAGIC.len() + 1],
            data[MAGIC.len() + 2],
            data[MAGIC.len() + 3],
        ]);
        if iters == 0 || iters > MAX_KDF_ITERS {
            return Err("同步包的密钥派生参数超出范围".into());
        }
        (iters, MAGIC.len() + ITERS_LEN)
    } else if &data[..MAGIC.len()] == MAGIC_V1 {
        (KDF_ITERS, MAGIC.len())
    } else {
        return Err("同步包格式不正确".into());
    };
    let need = header_len + SALT_LEN + NONCE_LEN + 16;
    if data.len() < need {
        return Err("同步包格式不正确".into());
    }
    let salt: [u8; SALT_LEN] = data[header_len..header_len + SALT_LEN]
        .try_into()
        .map_err(|_| "同步包头部损坏".to_string())?;
    let nonce: [u8; NONCE_LEN] = data[header_len + SALT_LEN..header_len + SALT_LEN + NONCE_LEN]
        .try_into()
        .map_err(|_| "同步包头部损坏".to_string())?;
    let header = &data[..header_len + SALT_LEN + NONCE_LEN];
    let ct = &data[header_len + SALT_LEN + NONCE_LEN..];
    let key = pbkdf2_sha256(password.as_bytes(), &salt, iters);
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| format!("密钥初始化失败：{e}"))?;
    let pt = cipher
        .decrypt(Nonce::from_slice(&nonce), Payload { msg: ct, aad: header })
        .map_err(|_| "口令错误或同步包已被篡改".to_string())?;
    Ok((pt, iters))
}

pub fn sync_dir(cfg: &XunyinConfig) -> PathBuf {
    let dir = cfg.sync.dir.trim();
    if dir.is_empty() {
        config::user_data_dir().join("sync")
    } else {
        PathBuf::from(dir)
    }
}

pub fn sync_file(cfg: &XunyinConfig) -> PathBuf {
    sync_dir(cfg).join("xunyin-sync.enc")
}

fn read_text(user_dir: &std::path::Path, name: &str) -> String {
    std::fs::read_to_string(user_dir.join(name)).unwrap_or_default()
}

/// 构造当前设备的同步包明文（测试可指定用户目录）。
pub fn build_bundle(cfg: &XunyinConfig, user_dir: &std::path::Path) -> SyncBundle {
    let mut exported = cfg.clone();
    // 不把本机专属同步路径/设备名/开关写进包，避免覆盖其他设备。
    exported.sync.dir.clear();
    exported.sync.device_name.clear();
    exported.sync.enabled = false;
    let device = if cfg.sync.device_name.trim().is_empty() {
        std::env::var("COMPUTERNAME").unwrap_or_else(|_| "xunyin-device".into())
    } else {
        cfg.sync.device_name.trim().to_string()
    };
    SyncBundle {
        version: BUNDLE_VERSION,
        exported_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        device,
        config: exported,
        custom_phrase: read_text(user_dir, "custom_phrase.txt"),
        hotwords: read_text(user_dir, "hotwords.txt"),
        assoc: read_text(user_dir, "assoc.txt"),
    }
}

/// 导出到同步目录（原子写）。
pub fn push(passphrase: &str) -> Result<String, String> {
    let cfg = config::load_config();
    if !cfg.sync.enabled {
        return Err("加密同步未启用（设置中心 → 同步与隐私 → 加密同步）".into());
    }
    let user_dir = config::user_data_dir();
    let bundle = build_bundle(&cfg, &user_dir);
    let plaintext = serde_json::to_vec(&bundle).map_err(|e| format!("同步包序列化失败：{e}"))?;
    if plaintext.len() > MAX_BUNDLE_BYTES {
        return Err("同步包超过大小上限".into());
    }
    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    random_bytes(&mut salt)?;
    random_bytes(&mut nonce)?;
    let sealed = seal_with(passphrase, &plaintext, &salt, &nonce, KDF_ITERS)?;
    if sealed.len() > MAX_BUNDLE_BYTES {
        return Err("同步包超过大小上限".into());
    }
    let dir = sync_dir(&cfg);
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建同步目录失败：{e}"))?;
    let file = sync_file(&cfg);
    crate::fsutil::write_atomic(&file, &sealed).map_err(|e| format!("写入同步包失败：{e}"))?;
    Ok(format!(
        "已导出加密同步包（{} 字节，设备 {}）到 {}",
        sealed.len(),
        bundle.device,
        file.display()
    ))
}

/// 解密同步包并应用到本机（保留本机 sync 配置）。
pub fn pull(passphrase: &str) -> Result<String, String> {
    let local = config::load_config();
    if !local.sync.enabled {
        return Err("加密同步未启用（设置中心 → 同步与隐私 → 加密同步）".into());
    }
    let file = sync_file(&local);
    if std::fs::metadata(&file).map(|m| m.len() as usize).unwrap_or(0) > MAX_BUNDLE_BYTES {
        return Err("同步包超过大小上限".into());
    }
    let data = std::fs::read(&file).map_err(|e| format!("读取同步包失败（{}）：{e}", file.display()))?;
    if data.len() > MAX_BUNDLE_BYTES {
        return Err("同步包超过大小上限".into());
    }
    let (pt, _) = open_with(passphrase, &data)?;
    let bundle: SyncBundle =
        serde_json::from_slice(&pt).map_err(|e| format!("同步包内容无法解析：{e}"))?;
    if bundle.version != BUNDLE_VERSION {
        return Err("同步包版本不兼容，请确认迅音版本一致".into());
    }
    apply_bundle(&bundle, &local)?;
    config::sync_schema_patch(&bundle_merged_cfg(&bundle, &local))
        .map_err(|e| format!("同步方案补丁失败：{e}"))?;
    crate::reload::mark(crate::reload::REQUEST_RELOAD);
    Ok(format!(
        "已导入来自 {} 的加密同步包（导出于 {}）",
        if bundle.device.trim().is_empty() { "未知设备" } else { &bundle.device },
        bundle.exported_at
    ))
}

fn bundle_merged_cfg(bundle: &SyncBundle, local: &XunyinConfig) -> XunyinConfig {
    let mut cfg = bundle.config.clone();
    cfg.sync = local.sync.clone();
    // 云端能力属于本机隐私开关，不能被另一台设备的同步包悄悄打开或改地址
    cfg.cloud = local.cloud.clone();
    cfg
}

fn apply_bundle(bundle: &SyncBundle, local: &XunyinConfig) -> Result<(), String> {
    let user_dir = config::user_data_dir();
    std::fs::create_dir_all(&user_dir).map_err(|e| format!("创建数据目录失败：{e}"))?;
    // 只覆盖同步包里确有内容的词表；空字段表示“对方没有这类数据”，
    // 不能据此删除本机已有数据。
    for (name, content) in [
        ("custom_phrase.txt", &bundle.custom_phrase),
        ("hotwords.txt", &bundle.hotwords),
        ("assoc.txt", &bundle.assoc),
    ] {
        let target = user_dir.join(name);
        if !content.trim().is_empty() {
            crate::fsutil::write_atomic(&target, content.as_bytes())
                .map_err(|e| format!("写入 {name} 失败：{e}"))?;
        }
    }
    let cfg = bundle_merged_cfg(bundle, local);
    config::save_config(&cfg).map_err(|e| format!("保存配置失败：{e}"))?;
    crate::assoc::reload();
    let _ = hotwords::load_user();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_roundtrip_and_tamper_detection() {
        let salt = [7u8; SALT_LEN];
        let nonce = [9u8; NONCE_LEN];
        let pt = b"hello xunyin";
        let sealed = seal_with("pass", pt, &salt, &nonce, 1000).unwrap();
        let (opened, _) = open_with_for_test("pass", &sealed).unwrap();
        assert_eq!(opened, pt);
        assert!(open_with_for_test("wrong", &sealed).is_err());
        let mut bad = sealed.clone();
        let n = bad.len() - 1;
        bad[n] ^= 1;
        assert!(open_with_for_test("pass", &bad).is_err());
        // 篡改 salt（AAD）也必须失败
        let mut bad_hdr = sealed.clone();
        bad_hdr[MAGIC.len() + ITERS_LEN] ^= 1;
        assert!(open_with_for_test("pass", &bad_hdr).is_err());
    }

    fn open_with_for_test(password: &str, data: &[u8]) -> Result<(Vec<u8>, u32), String> {
        open_with(password, data)
    }

    #[test]
    fn bundle_excludes_local_sync_settings() {
        let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("xunyin-sync-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let mut cfg = XunyinConfig::default();
        cfg.sync.enabled = true;
        cfg.sync.dir = "C:/local/only".into();
        cfg.sync.device_name = "pc-a".into();
        std::fs::write(base.join("custom_phrase.txt"), "你好\tnh\n").unwrap();
        let b = build_bundle(&cfg, &base);
        assert!(!b.config.sync.enabled);
        assert!(b.config.sync.dir.is_empty());
        assert_eq!(b.custom_phrase, "你好\tnh\n");
        assert!(b.assoc.is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }
}
