//! 校验：多音节输入里选「单字候选」是**部分选词** —— librime 不会立刻给 commit，
//! 而是把选中的字留在组合串里（"纯zai"）等用户继续选。
//!
//! 这个行为本身是 Rime 的设计，但 IME 侧必须处理对：否则下一次空格会把剩下的拼音
//! 一起上屏，用户看到的就是「选第一个字，结果把后面的字也带上了」（真实故障）。
//! 处理逻辑在 `xunyin-svc::logic::resolve_pick`（单测覆盖）；这里锁住的是它依赖的
//! 引擎前提，免得哪天换了 librime/方案后前提变了、单测却还绿着。
//!
//! 用法（用隔离的用户目录，别碰正在跑的服务）：
//!   $env:PROBE_SHARED_DIR="<repo>\xunyin-ime\rime\data"
//!   $env:PROBE_USER_DIR="<repo>\build\tmp\partial-select-user"
//!   cargo run --offline --example partial_select_check

use xunyin_rime::RimeEngine;

fn type_input(e: &mut RimeEngine, input: &str) {
    e.clear_composition();
    let _ = e.get_commit_text();
    for ch in input.chars() {
        e.process_key(ch as i32, 0);
    }
}

fn main() {
    let shared = std::env::var("PROBE_SHARED_DIR").expect("PROBE_SHARED_DIR");
    let user = std::env::var("PROBE_USER_DIR").expect("PROBE_USER_DIR");
    let input = std::env::var("PROBE_INPUT").unwrap_or_else(|_| "cunzai".to_string());

    let mut engine = RimeEngine::init(&shared, &user, "partial-select-check").expect("engine init");
    let _ = engine.deploy();
    for _ in 0..600 {
        if !engine.is_maintenance_mode() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    assert!(!engine.is_maintenance_mode(), "deploy did not finish");

    type_input(&mut engine, &input);
    let ctx = engine.get_context().expect("no context");
    let texts: Vec<String> = ctx.candidates.iter().map(|c| c.text.clone()).collect();
    println!("{input}: preedit={:?} cands={:?}", ctx.preedit, texts);
    let idx = texts
        .iter()
        .position(|t| t.chars().count() == 1)
        .unwrap_or_else(|| panic!("{input} 的候选里没有单字候选，换一个 PROBE_INPUT"));
    let picked = texts[idx].clone();

    let ok = engine.select_candidate_on_current_page(idx);
    let commit = engine.get_commit_text();
    let after = engine
        .get_context()
        .map(|c| c.preedit.clone())
        .unwrap_or_default();
    println!("选第 {idx} 个 [{picked}] -> ok={ok} commit={commit:?} 组合串={after:?}");

    assert!(ok, "选词接口返回失败");
    assert!(commit.is_empty(), "部分选词不应立刻给 commit（给了的话本校验的假设变了）");
    assert!(engine.is_composing(), "部分选词后引擎应仍在组合");
    assert!(
        after.contains(&picked),
        "组合串里应带着已选中的字（实际 {after:?}）"
    );

    // 清掉组合：剩下的拼音丢弃，已经选中的字由 IME 侧自己上屏。
    engine.clear_composition();
    assert!(!engine.is_composing(), "清组合后不应还在组合");
    let left = engine.get_context().map(|c| c.preedit).unwrap_or_default();
    assert!(left.is_empty(), "清组合后不应还留着拼音（{left:?}）");

    engine.finalize();
    println!("OK: 部分选词的引擎前提与处理逻辑一致。");
}
