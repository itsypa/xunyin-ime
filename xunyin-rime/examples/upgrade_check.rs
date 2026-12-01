//! 升级自检：把**旧版本 librime 建好的用户目录**直接喂给当前 rime.dll，
//! 验证"老用户升级后第一次启动"这条路。
//!
//! 背景：librime 1.18.0 把 prism 格式从 4.0 升到 5.0。旧缓存能不能直接读、
//! 引擎初始化后会不会自己开始重建、重建完能不能出候选 —— 这三件事决定老用户
//! 升级后是不是"一个字都打不出来"。
//!
//! librime 自己只看词表有没有改，不会因为派生文件格式变了就重建；所以
//! `RimeEngine::init` 会比 installation.yaml 里的 `rime_version` 和当前
//! rime.dll 版本，不一致就起一次完整部署（本示例验证这条路径）。
//!
//! 用法（务必用**拷贝**出来的用户目录，别碰正在跑的真实数据）：
//!   $env:PROBE_SHARED_DIR="<repo>\xunyin-ime\rime\data"
//!   $env:PROBE_USER_DIR="<repo>\build\tmp\upgrade-user"
//!   cargo run --example upgrade_check
//!
//! 第一次跑（旧版本建的用户目录）：maint_at_init=true，等部署完成后出候选；
//! 再跑一次（版本标记已更新）：maint_at_init=false，直接出候选。

use xunyin_rime::RimeEngine;

fn candidates(e: &mut RimeEngine, input: &str) -> Vec<String> {
    e.clear_composition();
    let _ = e.get_commit_text();
    for ch in input.chars() {
        e.process_key(ch as i32, 0);
    }
    e.get_context()
        .map(|c| c.candidates.into_iter().map(|c| c.text).collect())
        .unwrap_or_default()
}

fn main() {
    let shared = std::env::var("PROBE_SHARED_DIR").expect("PROBE_SHARED_DIR");
    let user = std::env::var("PROBE_USER_DIR").expect("PROBE_USER_DIR");

    let mut engine = RimeEngine::init(&shared, &user, "upgrade-check").expect("engine init");
    let maint = engine.is_maintenance_mode();
    println!(
        "version={:?} maint_at_init={maint}",
        engine.api_version()
    );
    if maint {
        let done = engine.wait_deploy(300_000);
        println!("upgrade deploy done={done} maint_after={}", engine.is_maintenance_mode());
    }

    let list = candidates(&mut engine, "nihao");
    println!("candidates={list:?}");
    engine.finalize();
    assert!(
        list.iter().any(|c| c == "你好"),
        "升级后「你好」不在候选里：{list:?}"
    );
    println!("OK: 升级路径可用");
}
