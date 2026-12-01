//! 临时校验：翻页之后“选词”必须上屏**当前页**的候选。
//!
//! 背景：librime 的 `select_candidate` 是整份候选表的全局下标，而候选窗/数字键/
//! 鼠标点击给的永远是页内下标。翻到第 2 页后用它选第 1 个，会选到第 1 页第 1 个，
//! 表现就是“候选词选项与上屏词不一致”。`select_candidate_on_current_page` 才对。
//!
//! 用法（用隔离的用户目录，别碰正在跑的服务）：
//!   $env:PROBE_SHARED_DIR="<repo>\xunyin-ime\rime\data"
//!   $env:PROBE_USER_DIR="<repo>\build\tmp\page-select-user"
//!   cargo run --example page_select_check

use xunyin_rime::RimeEngine;

fn texts(ctx: &xunyin_rime::RimeContextSnapshot) -> Vec<String> {
    ctx.candidates.iter().map(|c| c.text.clone()).collect()
}

fn main() {
    let shared = std::env::var("PROBE_SHARED_DIR").expect("PROBE_SHARED_DIR");
    let user = std::env::var("PROBE_USER_DIR").expect("PROBE_USER_DIR");
    let input = std::env::var("PROBE_INPUT").unwrap_or_else(|_| "a".to_string());

    let mut engine = RimeEngine::init(&shared, &user, "page-select-check").expect("engine init");
    let _ = engine.deploy();
    for _ in 0..600 {
        if !engine.is_maintenance_mode()
            && std::path::Path::new(&user).join("build").join("default.yaml").exists()
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    assert!(!engine.is_maintenance_mode(), "deploy did not finish");

    let type_input = |e: &mut RimeEngine| {
        e.clear_composition();
        let _ = e.get_commit_text();
        for ch in input.chars() {
            e.process_key(ch as i32, 0);
        }
    };

    type_input(&mut engine);
    let page0 = engine.get_context().expect("no context (page 0)");
    println!(
        "{input}: page0 page_no={} page_size={} cands={:?}",
        page0.page_no,
        page0.page_size,
        texts(&page0)
    );

    let consumed = engine.process_key(0xFF56, 0); // Page_Down
    let page1 = engine.get_context().expect("no context (page 1)");
    println!(
        "{input}: page1 (Page_Down consumed={consumed}) page_no={} page_size={} cands={:?}",
        page1.page_no,
        page1.page_size,
        texts(&page1)
    );
    assert_eq!(page1.page_no, 1, "没有翻到第 2 页，换一个候选更多的 PROBE_INPUT");
    let want = page1.candidates[0].text.clone();

    // 1.18 的候选预览：翻页后高亮候选（页内第 0 个）必须就是 want。
    // 预览和 get_context 走的是同一份高亮状态，但预览多给了"候选前/后"的切分，
    // 顺手验证新接口在翻页后仍然指向当前页的候选。
    if let Some(preview) = engine.candidate_preview() {
        println!(
            "preview: before={:?} selected={:?} after={:?}",
            preview.before, preview.selected, preview.after
        );
        assert_eq!(preview.selected, want, "候选预览指向的不是当前页高亮的候选");
    } else {
        println!("preview 接口不可用（老版本 rime.dll？）");
    }

    // 旧接口（全局下标）：页内 0 会被当成全局 0
    type_input(&mut engine);
    let _ = engine.process_key(0xFF56, 0);
    let ok_old = engine.select_candidate(0);
    let old_commit = engine.get_commit_text();
    println!("select_candidate(0)                  ok={ok_old} commit={old_commit:?}");

    // 新接口（页内下标）
    type_input(&mut engine);
    let _ = engine.process_key(0xFF56, 0);
    let ok_new = engine.select_candidate_on_current_page(0);
    let new_commit = engine.get_commit_text();
    println!(
        "select_candidate_on_current_page(0)  ok={ok_new} commit={new_commit:?} (期望 {want:?})"
    );

    engine.finalize();
    assert_eq!(new_commit, want, "当前页选词没有上屏当前页的候选");
    assert_ne!(old_commit, want, "旧接口居然也对？这个输入区分不出问题，换一个");
    println!("OK: 当前页选词正确，旧接口会选错页。");
}
