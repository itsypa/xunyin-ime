//! 输入逻辑：**这就是"输入法本体"，从 TSF DLL 搬过来**（第 2 阶段）。
//!
//! 搬过来的东西：按键判定（顿号直上屏、Ctrl+数字删词、Ctrl+. 中英标点、Shift 中英、
//! v 模式、快捷输入 rq/sj/xq、自定义标点、回车行为）、候选（叠加候选 + 黑名单过滤）、
//! 联想学习、引擎热重载。
//!
//! 留在 DLL 的只有 TSF 适配（把这里返回的组合串/上屏文本写进宿主应用）——所以改这里的
//! 逻辑**不用重开 Edge/ChatGPT**：DLL 只转发按键，逻辑在服务里随时可重启。

use xunyin_rime::keycode::{char_keycode, is_dunhao_key, vk_to_punct};
use xunyin_rime::preedit::{build as build_preedit, format as format_preedit, move_caret};
use xunyin_rime::RimeEngine;
use xunyin_rime::{assist, assoc, blocklist, phrases, quick_input};
use std::collections::HashMap;

/// 一次按键的处理结果。类型定义在共享 crate 里（xunyin-rime::svc_proto::Reply），
/// DLL 反序列化用的是同一份，不会写歪。
pub use xunyin_rime::svc_proto::Reply;

/// 服务内的输入状态（对应 DLL 里那份 SharedState 的"逻辑部分"）。
pub struct Logic {
    engine: Option<RimeEngine>,
    /// 正在后台重建索引（分钟级）。这期间按键直接让宿主退回自己的逻辑，
    /// 不能让宿主在管道上等超时。
    redeploying: bool,
    /// 按应用记的中英状态：应用名（宿主 exe，如 "wps.exe"）→ (ascii_mode, 最近一次使用时间 ms)。
    ///
    /// 输入逻辑搬进服务后，所有应用共用同一个会话，于是"在 A 应用切到英文"会连累 B 应用。
    /// 原来每个宿主进程各有自己的引擎，天然是各记各的；这里把那份行为补回来。
    ///
    /// **按 exe 名而不是 pid**：WPS/Office 这类多进程应用（窗口在 wps.exe、单元格编辑在
    /// et.exe）按 pid 记会出现"同一个表格里中英状态来回跳"；按 pid 记的旧数据也不再管用。
    app_modes: HashMap<String, (bool, u64)>,
    /// pid → 宿主 exe 名（hello 里登记）；没有就用 pid 字符串当键
    client_app: HashMap<u32, String>,
    /// 上一次发按键的客户端（切换客户端时保存/恢复它的中英状态）
    last_client: Option<u32>,
    /// 叠加候选文本（快捷输入 / 联想 / v 模式）
    overlay: Vec<String>,
    /// 叠加候选的注释
    overlay_comments: Vec<String>,
    /// 显示下标 → Rime 候选下标（黑名单过滤后要用）
    cand_map: Vec<usize>,
    /// v 模式缓冲（含开头的 v）
    v_mode: Option<String>,
    /// 网址 / 邮箱补全的缓冲串（自己维护，见 `xunyin_rime::web_mode`）
    web: Option<xunyin_rime::web_mode::Buf>,
    /// 上次上屏的文本与时间（联想学习）
    last_commit: Option<(String, std::time::Instant)>,
    /// 联想候选
    assoc_followers: Vec<String>,
    /// 长句预测候选（由最近两次上屏组成的上下文预测）
    predict_followers: Vec<String>,
    /// 本次候选列表中追加在 Rime 候选之后的联想/预测候选（正在打字时显示）
    assoc_tail: Vec<String>,
    /// 再上一次上屏（用于长句上下文预测；超时则清空）
    second_last_commit: Option<String>,
    /// 客户端 DLL 是否支持「部分选词继续组合」（hello 里的 partial_select）。
    /// 老 DLL 只认「选了哪条就上屏哪条」，回空 commit 会把它的组合串清掉。
    client_partial: HashMap<u32, bool>,
}

impl Logic {
    pub fn new() -> Self {
        Logic {
            engine: None,
            redeploying: false,
            app_modes: load_app_modes(),
            client_app: HashMap::new(),
            last_client: None,
            overlay: Vec::new(),
            overlay_comments: Vec::new(),
            cand_map: Vec::new(),
            v_mode: None,
            web: None,
            last_commit: None,
            assoc_followers: Vec::new(),
            predict_followers: Vec::new(),
            assoc_tail: Vec::new(),
            second_last_commit: None,
            client_partial: HashMap::new(),
        }
    }

    /// 引擎懒初始化（首次按键时）。
    fn engine(&mut self) -> Option<&mut RimeEngine> {
        if self.engine.is_none() {
            if self.redeploying {
                return None;
            }
            let (shared, user) = data_dirs();
            if std::fs::create_dir_all(&user).is_err() {
                return None;
            }
            // 方案补丁（自学习 / 候选来源）必须和 config.json 一致。
            // 以前只有「保存设置」会写它：配置在别处被重置/导入覆盖、或旧版本遗留时，
            // 补丁就停在旧状态（比如早已移除的口音规则还留在文件里，`ni` 能打出 `li`
            // 的字）。这里启动时自检一次：不一致就写回/删掉，并重建索引让它立刻生效。
            let cfg = xunyin_rime::config::load_config();
            let patch_changed = match xunyin_rime::config::sync_schema_patch(&cfg) {
                Ok(changed) => changed,
                Err(e) => {
                    crate::log(format!("方案补丁同步失败：{e}"));
                    false
                }
            };
            // 方案清单也要自检：升级安装带着旧 `default.custom.yaml`（只列了全拼）
            // 时，小鹤即使已经在数据目录里也不会出现在方案菜单里。补进清单后必须
            // 重建索引，否则引擎注册表里仍然没有它。
            let list_changed = match xunyin_rime::schema_list::sync_default_patch(
                &shared,
                &user,
                cfg.input.page_size,
            ) {
                Ok(changed) => changed,
                Err(e) => {
                    crate::log(format!("方案清单同步失败：{e}"));
                    false
                }
            };
            if patch_changed || list_changed {
                // 旧索引已经和配置对不上：跳过"先建一个旧引擎"，直接走重建流程，
                // 重建期间按键照旧放行给宿主（与手动「重新部署」同一条路径）。
                crate::log("方案补丁/清单与配置不一致：已修正，开始重建索引");
                if let Some((shared, user)) = self.begin_redeploy() {
                    std::thread::spawn(move || {
                        let ok = Logic::deploy_redeploy(&shared, &user);
                        crate::with_logic(|l| l.finish_redeploy());
                        crate::log(format!("方案补丁重建索引结束（{ok}）"));
                    });
                    return None;
                }
            }
            // librime 1.19.0 起支持把引擎日志接到宿主日志系统；
            // 引擎日志统一转写进 svc.log，排障时不必再翻多个 rime.*.log 文件。
            let _ = xunyin_rime::rime_engine::forward_librime_logs_to(forward_rime_log);
            match RimeEngine::init(
                &shared.to_string_lossy(),
                &user.to_string_lossy(),
                "xunyin-svc",
            ) {
                Ok(mut e) => {
                    let maint = e.is_maintenance_mode();
                    crate::log(format!("引擎 init 完成：维护模式={maint}"));
                    if maint {
                        let _ = e.deploy_full();
                        let done = e.wait_deploy(20_000);
                        crate::log(format!("首次部署结束={done}"));
                    }
                    apply_config(&mut e);
                    crate::log(format!("引擎就绪（shared={}）", shared.display()));
                    let (rb, rs) = crate::crashlog::module_base("rime.dll");
                    crate::log(format!(
                        "模块基址：rime.dll base=0x{rb:X} size=0x{rs:X}（崩溃日志里 rva= 开头的是本进程自身）"
                    ));
                    // 诊断：FFI 结构体尺寸与 rime.dll 是否一致。
                    // 不一致会导致 librime 越界写我们的结构体 → 堆损坏 → 下次分配时
                    // 0xC0000005（本轮崩溃的表现正是这样）。
                    crate::log(format!(
                        "ABI 自检：api_version={:?} librime sizeof(RimeApi)={} 我方 sizeof(RimeApi)={} sizeof(RimeContext)={} sizeof(RimeStatus)={}",
                        e.api_version(),
                        e.api_data_size() + 4,
                        std::mem::size_of::<xunyin_rime::rime_ffi::RimeApi>(),
                        std::mem::size_of::<xunyin_rime::rime_ffi::RimeContext>(),
                        std::mem::size_of::<xunyin_rime::rime_ffi::RimeStatus>(),
                    ));
                    self.engine = Some(e);
                }
                Err(e) => {
                    crate::log(format!("引擎初始化失败：{e}"));
                    return None;
                }
            }
        }
        self.engine.as_mut()
    }

    /// 处理一次按键。`mask` 是 kRimeModifier* 位掩码，`shift` 是 Shift 是否按下。
    /// `client` 是宿主进程 pid：用来按应用记忆中英状态。
    pub fn key(&mut self, client: u32, vk: u32, mask: i32, shift: bool) -> Reply {
        if self.redeploying {
            // 索引在后台重建：不接按键，让宿主立刻退回它自己的逻辑（打字不卡）
            return Reply {
                consume: false,
                error: Some("引擎重建中".into()),
                ..Default::default()
            };
        }
        let cfg = xunyin_rime::config::load_config();
        self.switch_client(client, &cfg);
        let ctrl = mask & xunyin_rime::kRimeModifierControl != 0;
        let alt = mask & xunyin_rime::kRimeModifierAlt != 0;
        let mut out = Reply {
            engine_ok: self.engine().is_some(),
            page_size: cfg.input.page_size as usize,
            ascii: cfg.input.ascii_mode,
            full: cfg.input.full_shape,
            punct: cfg.input.ascii_punct,
            ..Default::default()
        };
        // 状态在按键开头读一次就够（中英/全半角/中英标点三个开关）。
        self.read_options(&mut out);
        if let Some(note) = xunyin_rime::rime_engine::abi_note() {
            crate::log(format!("⚠️ ABI：{note}"));
        }
        // ── Ctrl 组合 ────────────────────────────────────────────────
        if ctrl && !alt {
            // Ctrl+.：中英标点
            if vk == 0xBE {
                let mut c = xunyin_rime::config::load_config();
                c.input.ascii_punct = !c.input.ascii_punct;
                let _ = xunyin_rime::config::save_config(&c);
                if let Some(e) = self.engine() {
                    e.refresh_options(vec![("ascii_punct".into(), c.input.ascii_punct)]);
                }
                out.consume = true;
                out.punct = c.input.ascii_punct;
                return out;
            }
            // Ctrl+空格：中英切换（可选设置）
            if vk == 0x20 && cfg.input.toggle_key == "ctrl_space" {
                if let Some(e) = self.engine() {
                    let mode = e.get_option("ascii_mode");
                    e.set_option("ascii_mode", !mode);
                    out.ascii = !mode;
                }
                out.consume = true;
                return out;
            }
            // Ctrl+数字：删词（当前页第 N 个）。
            // 只有正在组合、或还有叠加候选时才把 Ctrl+数字当成删词；
            // 空闲状态下不能吞掉，否则所有应用里 Ctrl+1..9 都会失效。
            if (0x31..=0x39).contains(&vk)
                && cfg.input.delete_key == "ctrl_digit"
                && (self
                    .engine
                    .as_mut()
                    .map(|e| e.is_composing())
                    .unwrap_or(false)
                    || !self.overlay.is_empty())
            {
                let idx = (vk - 0x31) as usize;
                out.consume = true;
                self.delete_at(idx, &mut out);
                return out;
            }
            // 其它 Ctrl 组合交给应用
            return out;
        }
        if alt {
            return out;
        }
        // ── v 模式 ─────────────────────────────────────────────────
        if cfg.input.enable_quick_input {
            if let Some(done) = self.v_mode_key(vk, shift, &mut out) {
                out.consume = done;
                return out;
            }
            // ── 网址 / 邮箱补全 ────────────────────────────────────
            if let Some(done) = self.web_key(vk, shift, &mut out) {
                out.consume = done;
                return out;
            }
        }
        // ── 叠加候选选择键（空格 / 1-9）─────────────────────────────
        if let Some(done) = self.overlay_select(vk, &mut out) {
            out.consume = done;
            return out;
        }
        // ── 组合中方向键：逐个字母移动光标（跳过音节分隔符），两端停住 ──
        // 光标状态在引擎里（set_caret_pos），所以这一步必须在服务侧做，
        // 否则宿主 DLL 移动的光标与服务引擎里的组合状态会错位。
        if (vk == 0x25 || vk == 0x27)
            && self
                .engine()
                .map(|e| e.is_composing())
                .unwrap_or(false)
        {
            let sep = cfg.input.separator();
            let moved = {
                let Some(e) = self.engine() else { return out };
                let Some(s) = e.get_context() else {
                    return out;
                };
                let p = build_preedit(&s.preedit, sep);
                let caret = p
                    .to_display
                    .get(s.cursor_pos.min(s.preedit.len()))
                    .copied()
                    .unwrap_or(p.display.len());
                let new_caret = move_caret(&p.display, sep, caret, vk == 0x25);
                let raw = p.to_raw.get(new_caret).copied().unwrap_or(s.preedit.len());
                e.set_caret_pos(raw);
                new_caret
            };
            // 移动后重新取一次上下文：组合串与候选都照旧，只有光标变了
            let commit = String::new();
            let snapshot = self.engine().and_then(|e| e.get_context());
            self.after_key(commit, snapshot, &cfg, &mut out);
            out.consume = true;
            out.caret = moved;
            return out;
        }
        // ── 顿号键（中文标点、不带 Shift）→ 直接上屏「、」─────────────
        let composing = self.engine().map(|e| e.is_composing()).unwrap_or(false);
        if is_dunhao_key(vk, shift) && !composing {
            // 不用 get_status（见文件内说明），改读开关
            let ascii_now = self
                .engine()
                .map(|e| e.get_option("ascii_mode"))
                .unwrap_or(false);
            if !ascii_now && !cfg.input.ascii_punct {
                // 陈旧叠加候选（快捷输入/联想/短语）必须先清掉，
                // 否则下一次空格或数字仍会提交上一屏的隐藏候选。
                self.cancel_overlay();
                self.reset_assoc_context();
                out.consume = true;
                out.commit = "、".into();
                return out;
            }
        }
        // ── 走 Rime ────────────────────────────────────────────────
        let keycode = char_keycode(vk, shift);
        let enter_behavior = cfg.input.enter_behavior.clone();
        let mut custom_commit: Option<String> = None;
        let consumed = if vk == 0x0D && enter_behavior != "commit" {
            if let Some(e) = self.engine() {
                if e.is_composing() {
                    e.clear_composition();
                }
            }
            self.cancel_overlay();
            match enter_behavior.as_str() {
                "clear" => true,
                _ => false, // newline：交给宿主换行
            }
        } else if let Some(ch) = vk_to_punct(vk, shift) {
            // 自定义标点优先（中文标点模式下）
            let ascii_now = self
                .engine()
                .map(|e| e.get_option("ascii_mode"))
                .unwrap_or(false);
            let hit = if cfg.input.ascii_punct || ascii_now {
                None
            } else {
                cfg.input.punct_lookup(ch)
            };
            match hit {
                Some(text) => {
                    let mut t = String::new();
                    if let Some(e) = self.engine() {
                        if e.is_composing() {
                            let _ = e.commit_composition();
                            t.push_str(&e.get_commit_text());
                        }
                    }
                    t.push_str(&text);
                    custom_commit = Some(t);
                    true
                }
                None => self
                    .engine()
                    .map(|e| e.process_key(keycode, mask))
                    .unwrap_or(false),
            }
        } else {
            self.engine()
                .map(|e| e.process_key(keycode, mask))
                .unwrap_or(false)
        };
        out.consume = consumed;
        if !consumed {
            self.cancel_overlay();
            if is_punctuation_vk(vk) {
                self.reset_assoc_context();
            }
            return out;
        }
        // ── 取出结果 ──────────────────────────────────────────────
        let (commit, snapshot) = {
            let e = match self.engine() {
                Some(e) => e,
                None => return out,
            };
            let commit = custom_commit
                .unwrap_or_else(|| e.get_commit_text())
                .clone();
            (commit, e.get_context())
        };
        self.after_key(commit, snapshot, &cfg, &mut out);
        self.remember_current_mode(&cfg);
        out
    }

    /// 候选窗点击：`display_index` 是**显示列表**里的下标（服务负责换算）。
    pub fn select(&mut self, client: u32, display_index: usize) -> Reply {
        let cfg = xunyin_rime::config::load_config();
        self.switch_client(client, &cfg);
        let mut out = Reply {
            consume: true,
            page_size: cfg.input.page_size as usize,
            ..Default::default()
        };
        if display_index < self.overlay.len() {
            let text = self.overlay[display_index].clone();
            if let Some(e) = self.engine() {
                e.clear_composition();
            }
            self.cancel_overlay();
            self.learn_and_set_assoc(&text, &cfg);
            out.commit = text;
            out.candidates = self.overlay.clone();
            out.comments = self.overlay_comments.clone();
            out.overlay_len = self.overlay.len();
            out.selected = 0;
            return out;
        }
        let disp = display_index - self.overlay.len();
        if disp >= self.cand_map.len() {
            let tail_idx = disp - self.cand_map.len();
            if let Some(text) = self.assoc_tail.get(tail_idx).cloned() {
                if let Some(e) = self.engine() {
                    e.clear_composition();
                }
                self.cancel_overlay();
                self.assoc_tail.clear();
                self.learn_and_set_assoc(&text, &cfg);
                out.commit = text;
                out.candidates = self.overlay.clone();
                out.comments = self.overlay_comments.clone();
                out.overlay_len = self.overlay.len();
                out.selected = 0;
                return out;
            }
        }
        let rime_idx = self.cand_map.get(disp).copied().unwrap_or(disp);
        let mut commit = String::new();
        // 部分选词：候选只覆盖输入的一部分（`cunzai` 里选「寸」）。
        let mut partial = false;
        // 老 DLL 不认「继续组合」这种回复（commit 为空 + preedit 是剩下的拼音），
        // 它只会按 commit 上屏、空 commit 就当清空 —— 那就退回旧行为：只上屏选中的
        // 那一条。只有声明了 partial_select 的 DLL 才走「挨个选词」。
        let partial_ok = self.client_partial.get(&client).copied().unwrap_or(false);
        let picked = if partial_ok {
            None
        } else {
            self.engine()
                .and_then(|e| e.get_context())
                .and_then(|c| c.candidates.get(rime_idx).map(|x| x.text.clone()))
        };
        if let Some(e) = self.engine() {
            // 必须选「当前页」：ime 侧给的永远是页内下标，librime 的
            // select_candidate 却是跨页全局下标，翻页后会选到第一页的词。
            if e.select_candidate_on_current_page(rime_idx) {
                commit = e.get_commit_text();
                // librime 这时已经把选中的词并进组合串、剩下的拼音留在组合里
                // （"寸zai"）——正好就是「挨个选词」：下一次选词只针对剩下的拼音，
                // 剩下的如果正好是固定词组，候选里也会给出来。
                //
                // 这里必须把新的组合串和候选取出来回给宿主，并且**按键算已消费**：
                // 漏了消费，这颗数字键会再交给 Rime，在剩下的拼音上又选一次 ——
                // 用户看到的就是「选第一个字，把后面的字也一起选了」。
                partial = commit.is_empty() && e.is_composing();
            }
        }
        if !commit.is_empty() {
            self.cancel_overlay();
            self.learn_and_set_assoc(&commit, &cfg);
            out.commit = commit;
            out.candidates = self.overlay.clone();
            out.comments = self.overlay_comments.clone();
            out.overlay_len = self.overlay.len();
            out.selected = 0;
        } else if partial && partial_ok {
            self.cancel_overlay();
            let snapshot = self.engine().and_then(|e| e.get_context());
            self.after_key(String::new(), snapshot, &cfg, &mut out);
            out.consume = true;
        } else if partial {
            // 老 DLL：选哪条就只上屏哪条，剩下的拼音丢掉（它只能这么用）。
            if let Some(text) = picked {
                if let Some(e) = self.engine() {
                    e.clear_composition();
                }
                self.cancel_overlay();
                self.learn_and_set_assoc(&text, &cfg);
                out.commit = text;
                out.candidates = self.overlay.clone();
                out.comments = self.overlay_comments.clone();
                out.overlay_len = self.overlay.len();
                out.selected = 0;
            } else {
                out.consume = false;
            }
        } else {
            out.consume = false;
        }
        out
    }

    /// 记下某个客户端 DLL 是否支持「部分选词继续组合」（`hello` 里的 partial_select）。
    pub fn set_client_partial(&mut self, client: u32, on: bool) {
        self.client_partial.insert(client, on);
    }

    /// 登记客户端对应的宿主 exe 名（hello 里带的 "app"）。
    /// 按应用名记中英状态，多进程应用（WPS：wps.exe 放窗口、et.exe 放单元格编辑）
    /// 才不会在同一个表格里来回切中英。
    pub fn set_client_app(&mut self, client: u32, app: &str) {
        let name = sanitize_app_name(app);
        if name.is_empty() {
            return;
        }
        // pid 会不停换（每次开应用都新 pid），别让它无限长
        if self.client_app.len() > 512 {
            self.client_app.clear();
        }
        self.client_app.insert(client, name);
    }

    /// 上屏后学习：记录「上一词 → 本词」与「前两词上下文 → 本词」，并计算联想/长句预测。
    fn record_commit(&mut self, commit: &str, cfg: &xunyin_rime::XunyinConfig) {
        if commit.is_empty() {
            return;
        }
        // 标点/符号上屏后不联想：清掉上一次词留下的联想上下文，也不把带标点的
        // 文本当成下一词的联想前词（避免「你好，」之后又冒出联想候选）。
        if !is_pure_word(commit) {
            self.reset_assoc_context();
            return;
        }
        // 隐私模式只影响「是否写入」：已有联想表仍可用于只读提示，
        // 但绝不新增/更新关联词与词频（UI 承诺「不记录学习与词频」）。
        let allow_learning = !cfg.input.private_mode;
        let show_assoc = cfg.input.enable_assoc;
        let show_predict = cfg.input.enable_sentence_predict;
        let learn_assoc = show_assoc && allow_learning;
        let learn_predict = show_predict && allow_learning;
        let old_last = self.last_commit.take();
        let fresh_prev = old_last
            .as_ref()
            .filter(|(_, t)| t.elapsed() < std::time::Duration::from_secs(5));
        if learn_assoc || learn_predict {
            if let Some((p, _)) = fresh_prev {
                // 关闭「词语联想」时不能偷偷把单词关系写进 assoc.txt（隐私设置要名副其实）；
                // 长句预测只使用两词上下文自己的记录，不依赖这一条。
                if learn_assoc {
                    assoc::learn_and_maybe_save(p, commit);
                }
                if learn_predict {
                    if let Some(second) = self.second_last_commit.as_ref() {
                        let ctx = format!("{second} {p}");
                        if ctx.chars().count() <= 8 && ctx != commit {
                            assoc::learn_and_maybe_save(&ctx, commit);
                        }
                    }
                }
            }
        }
        self.second_last_commit = fresh_prev.map(|(p, _)| p.clone());
        self.assoc_followers = if show_assoc {
            assoc::followers(commit)
        } else {
            Vec::new()
        };
        self.predict_followers.clear();
        if show_predict {
            if let Some(second) = self.second_last_commit.as_ref() {
                let ctx = format!("{second} {commit}");
                if ctx.chars().count() <= 8 {
                    for w in assoc::followers(&ctx) {
                        if w != commit
                            && !self.assoc_followers.contains(&w)
                            && !self.predict_followers.contains(&w)
                        {
                            self.predict_followers.push(w);
                        }
                    }
                }
            }
        }
        self.last_commit = Some((commit.to_string(), std::time::Instant::now()));
    }

    /// 清空联想上下文（标点输入或不消费的标点按键之后调用）。
    fn reset_assoc_context(&mut self) {
        self.assoc_followers.clear();
        self.predict_followers.clear();
        self.last_commit = None;
        self.second_last_commit = None;
    }

    /// 上屏后：只学习并保存联想上下文，不把联想候选直接摆出来。
    /// 联想候选只在用户继续打字（组合串非空）时显示。
    fn learn_and_set_assoc(&mut self, commit: &str, cfg: &xunyin_rime::XunyinConfig) {
        if commit.is_empty() {
            return;
        }
        self.record_commit(commit, cfg);
        self.overlay.clear();
        self.overlay_comments.clear();
        self.cancel_overlay();
        self.cand_map.clear();
        self.assoc_tail.clear();
    }

    /// 预热：把引擎初始化（首次还要编译词库索引）提前到"宿主刚连上"的时候做完。
    ///
    /// 不做这一步的话，用户敲的第一颗键要等引擎初始化 + 首次部署（可能几十秒），
    /// 而宿主 DLL 不会等那么久（它会超时并退回本进程逻辑），体感就是"第一下没反应"。
    /// 返回值是给日志看的一句话。
    pub fn warmup(&mut self) -> String {
        let t0 = std::time::Instant::now();
        let ok = self.engine().is_some();
        format!("引擎就绪={ok}（{} ms）", t0.elapsed().as_millis())
    }

    /// 状态查询（状态栏 / 新会话初始状态用）。
    pub fn status(&mut self, client: u32) -> Reply {
        let cfg = xunyin_rime::config::load_config();
        self.switch_client(client, &cfg);
        let mut out = Reply {
            page_size: cfg.input.page_size as usize,
            ascii: cfg.input.ascii_mode,
            full: cfg.input.full_shape,
            punct: cfg.input.ascii_punct,
            engine_ok: self.engine.is_some() && !self.redeploying,
            ..Default::default()
        };
        // 状态查询不做引擎懒初始化（否则状态栏轮询会在空闲时触发首次部署）
        if !self.redeploying {
            if let Some(e) = self.engine.as_mut() {
                out.ascii = e.get_option("ascii_mode");
                out.full = e.get_option("full_shape");
                out.punct = e.get_option("ascii_punct");
            }
        }
        out
    }

    /// 命令（状态栏菜单等）：`toggle_mode` / `toggle_width` / `toggle_punct` /
    /// `reload` / `redeploy` / `select_schema:<id>`
    pub fn command(&mut self, client: u32, name: &str) -> Reply {
        let mut cfg = xunyin_rime::config::load_config();
        self.switch_client(client, &cfg);
        let mut commit = String::new();
        match name {
            // 裸 Shift 松开（对应设置里"中英切换键 = Shift"）：
            //   组合中 → 把拼音原样上屏，**不**切中英（用户：输入中按 Shift 直接出拼音）
            //   未组合 → 切换中英
            "shift_up" => {
                if let Some(e) = self.engine() {
                    if e.is_composing() {
                        let raw = e.get_input();
                        if !raw.is_empty() {
                            e.clear_composition();
                            self.cancel_overlay();
                            commit = raw;
                        }
                    } else {
                        let mode = e.get_option("ascii_mode");
                        e.set_option("ascii_mode", !mode);
                    }
                }
            }
            "toggle_mode" => {
                if let Some(e) = self.engine() {
                    let m = e.get_option("ascii_mode");
                    e.set_option("ascii_mode", !m);
                }
            }
            "toggle_width" => {
                cfg.input.full_shape = !cfg.input.full_shape;
                let _ = xunyin_rime::config::save_config(&cfg);
                if let Some(e) = self.engine() {
                    e.refresh_options(vec![("full_shape".into(), cfg.input.full_shape)]);
                }
            }
            "toggle_punct" => {
                cfg.input.ascii_punct = !cfg.input.ascii_punct;
                let _ = xunyin_rime::config::save_config(&cfg);
                if let Some(e) = self.engine() {
                    e.refresh_options(vec![("ascii_punct".into(), cfg.input.ascii_punct)]);
                }
            }
            "reload" => self.reload(),
            // "redeploy"（重建索引）由 main.rs 特判走后台线程，不会到这里
            "redeploy" => self.reload(),
            // 宿主在同一个进程里换了焦点文档（资源管理器：搜索框 → 重命名框，
            // WPS/浏览器：单元格 → 编辑框）。上一个文档没上屏的组合串留在这，
            // 数字 1-9 会被当成选词、`-`/`=` 被当成翻页，用户看到的就是
            // “重命名时数字键打不出来”。
            "reset" => {
                if let Some(e) = self.engine.as_mut() {
                    if e.is_composing() {
                        e.clear_composition();
                        crate::log(format!("切换文档：清掉未上屏的组合（pid={client}）"));
                    }
                }
                self.cancel_overlay();
            }
            other => {
                if let Some(id) = other.strip_prefix("select_schema:") {
                    if let Some(e) = self.engine() {
                        let _ = e.select_schema(id);
                    }
                    cfg.input.schema = id.to_string();
                    let _ = xunyin_rime::config::save_config(&cfg);
                } else {
                    crate::log(format!("未知命令 {other}"));
                }
            }
        }
        let mut out = self.status(client);
        out.commit = commit;
        out.consume = true;
        out
    }

    /// 引擎热重载：收掉引擎再重建（配置/词库/方案变了时由 reload 标记触发）。
    /// **不重建索引**——那是分钟级操作，走 `begin_redeploy` + 后台线程。
    pub fn reload(&mut self) {
        if self.engine.is_none() {
            // 还没建过引擎（服务只是握手/心跳）→ 什么都不用做：
            // 下次真正建引擎时会读到最新的词库与配置。
            return;
        }
        sync_scheme_list();
        if let Some(e) = self.engine.as_mut() {
            e.finalize();
            self.engine = None;
        }
        let _ = self.engine(); // 重建
        crate::log("引擎已重载");
    }

    /// 重建索引第一步：把现有引擎收掉并打上"重建中"标记，返回部署所需的数据目录。
    /// **调用方拿到 job 后要在后台线程里跑 `deploy_redeploy`**，别在持锁时跑。
    pub fn begin_redeploy(&mut self) -> Option<(String, String)> {
        if self.redeploying {
            return None;
        }
        // 重建索引前先让方案补丁与配置一致：手动「重新部署」也要能把旧版本留下的
        // 补丁（比如早已移除的口音规则）一并清掉，而不是把旧规则再编译一遍。
        let cfg = xunyin_rime::config::load_config();
        match xunyin_rime::config::sync_schema_patch(&cfg) {
            Ok(true) => crate::log("重建索引前已按配置修正方案补丁"),
            Ok(false) => {}
            Err(e) => crate::log(format!("重建索引前同步方案补丁失败：{e}")),
        }
        sync_scheme_list();
        if let Some(e) = self.engine.as_mut() {
            e.finalize();
            self.engine = None;
        }
        self.redeploying = true;
        let (shared, user) = data_dirs();
        Some((
            shared.to_string_lossy().into_owned(),
            user.to_string_lossy().into_owned(),
        ))
    }

    /// 重建索引第三步：部署结束后重建引擎、清标记。
    pub fn finish_redeploy(&mut self) {
        self.redeploying = false;
        let _ = self.engine(); // 重建（会读到刚建好的新索引）
        crate::log("重新部署结束，引擎已用新索引重建");
    }

    /// 重建索引第二步：在**不持锁**的后台线程里调用。
    pub fn deploy_redeploy(shared: &str, user: &str) -> bool {
        xunyin_rime::RimeEngine::deploy_only(shared, user)
    }

    // ---------------- 内部 ----------------

    /// 换到某个宿主进程：把上一个进程的中英状态存下来，恢复这个进程自己的。
    /// 只在「按应用记忆」打开时做（设置中心可切换成全局统一）。
    fn switch_client(&mut self, client: u32, cfg: &xunyin_rime::XunyinConfig) {
        // 换了应用：丢掉上一个应用留下的临时缓冲（v 模式 / 网址邮箱补全）。
        // 不清的话，在 A 应用里敲了半截 `www.`（或 `v12`），切到 B 应用按的第一颗键
        // 会被当成"继续给 A 补全"，而这颗键本该属于 B。
        if self.last_client != Some(client) {
            self.v_mode = None;
            self.web = None;
            self.cancel_overlay();
            // 还没上屏的拼音也必须清掉：否则它算在"下一个应用"头上。
            // 真实案例：浏览器里敲了半截拼音没上屏就切到资源管理器重命名文件，
            // 数字键 1-0 / - / = 全被当成"给上个应用的候选选词"吞掉，一个字打不出来。
            if let Some(e) = self.engine.as_mut() {
                if e.is_composing() {
                    e.clear_composition();
                    crate::log(format!("切换应用：清掉上一个应用未上屏的组合（pid={client}）"));
                }
            }
        }
        if !cfg.input.per_app_mode || client == 0 {
            self.last_client = Some(client);
            return;
        }
        if self.last_client == Some(client) {
            return;
        }
        // 先记下上一个进程现在的状态
        if let Some(prev) = self.last_client {
            if let Some(e) = self.engine.as_mut() {
                let mode = e.get_option("ascii_mode");
                let key = self.app_key(prev);
                if self.app_modes.get(&key).map(|(m, _)| *m) != Some(mode) {
                    self.app_modes.insert(key, (mode, now_ms()));
                    save_app_modes(&self.app_modes);
                }
            }
        }
        // 再恢复这个应用自己的状态；没见过这个应用就用配置里的默认中英模式
        // （否则新开的应用会继承上一个应用的模式）
        let key = self.app_key(client);
        let want = match self.app_modes.get(&key) {
            Some((m, _)) => Some(*m),
            None => Some(cfg.input.ascii_mode),
        };
        if let Some(want) = want {
            if let Some(e) = self.engine.as_mut() {
                if e.get_option("ascii_mode") != want {
                    e.set_option("ascii_mode", want);
                    crate::log(format!("按应用记忆：{key} -> ascii={want}"));
                }
            }
        }
        self.last_client = Some(client);
    }

    /// 中英状态按什么记：宿主 exe 名优先（WPS 的 wps.exe / et.exe 各算一个），
    /// 没登记过就退回 pid（老 DLL 不发 app 字段）。
    fn app_key(&self, client: u32) -> String {
        self.client_app
            .get(&client)
            .cloned()
            .unwrap_or_else(|| format!("#{client}"))
    }

    /// 记下当前进程的状态（每次按键后调用，保证 Shift 切换也被记住）。
    fn remember_current_mode(&mut self, cfg: &xunyin_rime::XunyinConfig) {
        if !cfg.input.per_app_mode {
            return;
        }
        let Some(client) = self.last_client else { return };
        if let Some(e) = self.engine.as_mut() {
            let mode = e.get_option("ascii_mode");
            let key = self.app_key(client);
            if self.app_modes.get(&key).map(|(m, _)| *m) != Some(mode) {
                self.app_modes.insert(key, (mode, now_ms()));
                save_app_modes(&self.app_modes);
            }
        }
    }

    fn cancel_overlay(&mut self) {
        self.overlay.clear();
        self.overlay_comments.clear();
        // 映射跟着候选一起失效：留着旧的「显示下标 → Rime 下标」，下一次点击/数字键
        // 会按上一屏的候选去选，选到旁边那个词。
        self.cand_map.clear();
    }

    /// 删词：先找到显示位置对应的词，再调 librime + 记黑名单。
    fn delete_at(&mut self, index: usize, out: &mut Reply) {
        // 显示位置 → 页内 Rime 下标（黑名单过滤过，不能直接用显示位置）。
        // 叠加候选（快捷输入/联想）不在 Rime 候选表里，只能记黑名单、不能删词。
        let rime_idx = if index < self.overlay.len() {
            None
        } else {
            let disp = index - self.overlay.len();
            Some(self.cand_map.get(disp).copied().unwrap_or(disp))
        };
        let victim = match rime_idx {
            Some(ri) => self
                .engine()
                .and_then(|e| e.get_context())
                .and_then(|c| c.candidates.get(ri).map(|x| x.text.clone())),
            None => self.overlay.get(index).cloned(),
        };
        if let Some(w) = victim {
            if let Some(ri) = rime_idx {
                if let Some(e) = self.engine() {
                    // 删的必须是**页内 Rime 下标**：传显示下标时，黑名单过滤/
                    // 叠加候选造成的错位会把旁边那个词删掉。
                    let _ = e.delete_candidate_on_current_page(ri);
                }
            }
            blocklist::block(&w);
            // 不记用户词（日志可能被打进诊断包）：只记长度与结果
            crate::log(format!("删词：命中 1 条（{} 字）", w.chars().count()));
        }
        // 刷新候选
        let cfg = xunyin_rime::config::load_config();
        let snap = self.engine().and_then(|e| e.get_context());
        self.after_key(String::new(), snap, &cfg, out);
    }

    /// 上屏之后：联想学习 + 准备联想候选，并汇总组合串/候选返回给 DLL。
    fn after_key(
        &mut self,
        commit: String,
        snapshot: Option<xunyin_rime::RimeContextSnapshot>,
        cfg: &xunyin_rime::XunyinConfig,
        out: &mut Reply,
    ) {
        // 联想：学习「上一词 → 本词」，并取出本词之后的联想候选
        if !commit.is_empty() {
            self.record_commit(&commit, cfg);
        }
        // 组合串（按设置插音节分隔符）
        let sep = cfg.input.separator();
        let (preedit, caret) = snapshot
            .as_ref()
            .map(|s| format_preedit(&s.preedit, s.cursor_pos.min(s.preedit.len()), sep))
            .unwrap_or_default();
        // 叠加候选：快捷输入（rq/sj/xq）→ 联想 → Rime 候选
        let mut overlay: Vec<String> = Vec::new();
        let mut overlay_comments: Vec<String> = Vec::new();
        // 自定义短语优先：编码与原始输入完全一致时，短语排在最前（空格直接上屏）
        if cfg.input.enable_custom_phrase {
            if let Some(snap) = snapshot.as_ref() {
                let code: String = snap
                    .preedit
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect();
                for text in phrases::matching(&code) {
                    overlay.push(text.clone());
                    overlay_comments.push("短语".into());
                }
            }
        }
        if cfg.input.enable_quick_input {
            if let Some(t) = snapshot
                .as_ref()
                .and_then(|s| quick_input::trigger(&s.preedit))
            {
                for (text, comment) in quick_input::date_candidates(t, &quick_input::local_now()) {
                    overlay.push(text);
                    overlay_comments.push(comment);
                }
            }
        }
        // 长句纠错：仅当原输入仍在组合中时，用独立临时会话查询受控纠错变体
        if cfg.input.enable_correction && overlay.is_empty() {
            if let Some(snap) = snapshot.as_ref() {
                let code: String = snap
                    .preedit
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect();
                // 最多查 3 个受控变体（重复折叠 / 末尾误序 / 两者叠加），
                // 每个变体只取前 2 个候选，避免纠错结果淹没正常候选。
                for variant in assist::correction_variants(&code).into_iter().take(3) {
                    let seen: Vec<String> = snap.candidates.iter().map(|c| c.text.clone()).collect();
                    if let Some(e) = self.engine() {
                        for c in e.query_candidates_for(&variant, 2) {
                            if !c.text.is_empty()
                                && !seen.contains(&c.text)
                                && !overlay.contains(&c.text)
                            {
                                overlay.push(c.text);
                                overlay_comments.push("纠错".into());
                            }
                        }
                    }
                }
            }
        }
        // 字体里没有字形的候选（例如 𠲍 U+20C8D）GDI 会画成**空白**，用户看到的
        // 是一条空选项、点下去却上屏一个看不见的字。这种候选没用，直接不列出。
        // emoji 走系统字体回退能正常画出来，不受影响（见 xunyin_rime::glyph）。
        let font_family = cfg.appearance.font_family.clone();
        retain_readable(&mut overlay, &mut overlay_comments, &font_family);
        // Rime 候选 + 黑名单过滤 + 显示下标 → Rime 下标映射
        let (cands, comments, selected, page, page_size) = match snapshot.as_ref() {
            Some(s) => (
                s.candidates.iter().map(|c| c.text.clone()).collect::<Vec<_>>(),
                s.candidates.iter().map(|c| c.comment.clone()).collect::<Vec<_>>(),
                s.highlighted.max(0) as usize,
                s.page_no.max(0) as usize,
                s.page_size.max(0) as usize,
            ),
            None => (Vec::new(), Vec::new(), 0, 0, 0),
        };
        let mut cand_map: Vec<usize> = Vec::new();
        let mut f_c: Vec<String> = Vec::new();
        let mut f_m: Vec<String> = Vec::new();
        for (i, (t, m)) in cands.into_iter().zip(comments.into_iter()).enumerate() {
            // 短语已经作为叠加候选排在最前了，Rime 自己也认这些短语时别再重复显示
            if overlay.iter().any(|o| o == &t) {
                continue;
            }
            if blocklist::is_blocked(&t) {
                continue;
            }
            // 画不出来的字不列（否则候选框里是一条空白）
            if !xunyin_rime::glyph::readable(&font_family, &t) {
                continue;
            }
            cand_map.push(i);
            f_c.push(t);
            f_m.push(m);
        }
        // 联想/长句预测只在「正在打字」时出现：组合串非空且本次没有上屏。
        // 必须追加在 Rime 候选之后——放在前面会被当成第 1/2 个候选，按空格或数字
        // 选词时会先选中联想的词，而不是用户正在打的那个词。
        let mut tail: Vec<String> = Vec::new();
        let mut tail_comments: Vec<String> = Vec::new();
        if overlay.is_empty() && commit.is_empty() && !preedit.is_empty() {
            if cfg.input.enable_assoc {
                for w in self.assoc_followers.clone() {
                    if !overlay.contains(&w)
                        && !f_c.contains(&w)
                        && !tail.contains(&w)
                    {
                        tail.push(w);
                        tail_comments.push("联想".into());
                    }
                }
            }
            if cfg.input.enable_sentence_predict {
                for w in self.predict_followers.clone() {
                    if !overlay.contains(&w)
                        && !f_c.contains(&w)
                        && !tail.contains(&w)
                    {
                        tail.push(w);
                        tail_comments.push("长句预测".into());
                    }
                }
            }
        }
        retain_readable(&mut tail, &mut tail_comments, &font_family);
        self.assoc_tail = tail.clone();
        out.preedit = preedit;
        out.caret = caret;
        out.commit = commit;
        out.overlay_len = overlay.len();
        out.comments = overlay_comments
            .into_iter()
            .chain(f_m)
            .chain(tail_comments)
            .collect();
        out.candidates = overlay
            .iter()
            .cloned()
            .chain(f_c)
            .chain(tail)
            .collect();
        // 高亮位置也要换算：`selected` 是 Rime 页内下标，而显示列表被黑名单/
        // 叠加候选改过顺序与长度。直接照搬会把高亮画到另一个词上——看起来就是
        // “候选框选中的词和上屏的词不一致”。
        out.selected = if overlay.is_empty() {
            cand_map
                .iter()
                .position(|&ri| ri == selected)
                .unwrap_or(0)
        } else {
            0
        };
        out.page = page;
        if page_size > 0 {
            out.page_size = page_size;
        }
        // 记下这一屏候选：候选窗点击/删词要用它把"显示下标"换算回 Rime 下标。
        // 同时回给 DLL：服务若中途断线，DLL 的本地兜底也要按同一张映射选词
        // （黑名单过滤过候选后，显示下标和 Rime 下标不是一一对应的恒等关系）。
        out.cand_map = cand_map.clone();
        self.overlay = overlay;
        self.cand_map = cand_map;
        out.engine_ok = self.engine.is_some();
    }

    /// 从引擎读三个开关（中英 / 全半角 / 中英标点）。
    /// **只在按键开头调用**（见 after_key 里的说明：紧跟 process_key 之后调用会崩）。
    fn read_options(&mut self, out: &mut Reply) {
        if let Some(e) = self.engine() {
            out.ascii = e.get_option("ascii_mode");
            out.full = e.get_option("full_shape");
            out.punct = e.get_option("ascii_punct");
        }
    }

    /// v 模式（`v123` / `v1+2*3`）：Rime 的 speller 不收数字，这里自己维护组合串。
    /// 返回 Some(是否消费) —— None 表示没进 v 模式，继续走正常流程。
    fn v_mode_key(&mut self, vk: u32, shift: bool, out: &mut Reply) -> Option<bool> {
        if let Some(buf) = self.v_mode.clone() {
            if vk == 0x1B {
                self.v_mode = None;
                self.cancel_overlay();
                if let Some(e) = self.engine() {
                    e.clear_composition();
                }
                out.preedit.clear();
                return Some(true);
            }
            if vk == 0x08 {
                let mut chars: Vec<char> = buf.chars().collect();
                if chars.len() <= 1 {
                    self.v_mode = None;
                    self.cancel_overlay();
                    if let Some(e) = self.engine() {
                        e.clear_composition();
                    }
                    out.preedit.clear();
                } else {
                    chars.pop();
                    self.v_mode_update(&chars.into_iter().collect::<String>(), out);
                }
                return Some(true);
            }
            if vk == 0x20 || vk == 0x0D {
                let cands = quick_input::v_mode_candidates(&buf);
                let text = cands
                    .first()
                    .map(|(t, _)| t.clone())
                    .unwrap_or_else(|| buf.clone());
                self.v_mode = None;
                self.cancel_overlay();
                if let Some(e) = self.engine() {
                    e.clear_composition();
                }
                out.commit = text;
                out.preedit.clear();
                return Some(true);
            }
            if let Some(ch) = v_mode_char(vk, shift) {
                self.v_mode_update(&format!("{buf}{ch}"), out);
                return Some(true);
            }
            // 其它键：退出 v 模式，按键继续走正常流程
            self.v_mode = None;
            self.cancel_overlay();
            if let Some(e) = self.engine() {
                e.clear_composition();
            }
            out.preedit.clear();
            return None;
        }
        // 进入：Rime 组合里恰好是 "v"，紧接着按数字/运算符
        let ch = v_mode_char(vk, shift)?;
        let only_v = self
            .engine()
            .and_then(|e| e.get_context())
            .map(|c| c.preedit.eq_ignore_ascii_case("v"))
            .unwrap_or(false);
        if !only_v {
            return None;
        }
        self.v_mode_update(&format!("v{ch}"), out);
        Some(true)
    }

    fn v_mode_update(&mut self, buf: &str, out: &mut Reply) {
        self.v_mode = Some(buf.to_string());
        let cands = quick_input::v_mode_candidates(buf);
        let (items, comments): (Vec<String>, Vec<String>) = cands.into_iter().unzip();
        self.overlay = items.clone();
        self.overlay_comments = comments.clone();
        self.cand_map.clear();
        // v 模式的组合串就是缓冲区本身（Rime 里没有对应输入）
        if let Some(e) = self.engine() {
            e.clear_composition();
        }
        out.preedit = buf.to_string();
        out.caret = buf.encode_utf16().count();
        out.overlay_len = items.len();
        out.candidates = items;
        out.comments = comments;
        out.selected = 0;
    }

    /// 网址 / 邮箱补全的按键处理。
    ///
    /// 返回 `Some(是否消费)`：`None` = 既不在该模式里、这颗键也没触发它，继续走正常流程。
    ///
    /// 触发条件（都在中文组合里，因为英文模式字母是直接上屏的）：
    ///   * 组合串是纯字母时按 `@` → 邮箱补全（`zhangsan@` → `zhangsan@qq.com` 等）
    ///   * 组合串恰好是 `www` 时按 `.` → 网址补全（`www.baidu` → `www.baidu.com` 等）
    fn web_key(&mut self, vk: u32, shift: bool, out: &mut Reply) -> Option<bool> {
        if let Some(mut buf) = self.web.clone() {
            match vk {
                0x1B => {
                    // Esc：取消，什么都不上屏
                    self.web = None;
                    self.cancel_overlay();
                    out.preedit.clear();
                    out.caret = 0;
                    return Some(true);
                }
                0x08 => {
                    if buf.backspace() {
                        self.web = Some(buf);
                        self.web_update(out);
                        return Some(true);
                    }
                    // 已经退到模式前缀：退出模式，缓冲原样上屏
                    self.web = None;
                    self.cancel_overlay();
                    out.preedit.clear();
                    out.caret = 0;
                    out.commit = buf.text;
                    return Some(true);
                }
                0x0D => {
                    // 回车：原样上屏（就想打 www.baidu 这种半截的）
                    self.web = None;
                    self.cancel_overlay();
                    out.preedit.clear();
                    out.caret = 0;
                    out.commit = buf.text;
                    return Some(true);
                }
                0x20 => {
                    // 空格：挑第一个补全结果
                    let text = buf
                        .candidates()
                        .first()
                        .map(|(t, _)| t.clone())
                        .unwrap_or_else(|| buf.text.clone());
                    self.web = None;
                    self.cancel_overlay();
                    out.preedit.clear();
                    out.caret = 0;
                    out.commit = text;
                    return Some(true);
                }
                0x31..=0x39 => {
                    // 数字：有第 N 个候选就选它；没有这一项就当成普通字符（域名里常有数字）
                    let i = (vk - 0x31) as usize;
                    if let Some((text, _)) = buf.candidates().get(i) {
                        let text = text.clone();
                        self.web = None;
                        self.cancel_overlay();
                        out.preedit.clear();
                        out.caret = 0;
                        out.commit = text;
                        return Some(true);
                    }
                }
                _ => {}
            }
            if let Some(ch) = xunyin_rime::web_mode::char_for_key(vk, shift) {
                if buf.push(ch) {
                    self.web = Some(buf);
                    self.web_update(out);
                    return Some(true);
                }
            }
            // 其它键：退出模式，缓冲原样上屏，这颗键**交给应用**（不再过引擎，
            // 免得引擎的上屏文本把我们这段覆盖掉）。返回 false 让宿主放行。
            self.web = None;
            self.cancel_overlay();
            out.preedit.clear();
            out.caret = 0;
            out.commit = buf.text;
            return Some(false);
        }

        // ── 触发 ──
        let ch = xunyin_rime::web_mode::char_for_key(vk, shift)?;
        if ch != '@' && ch != '.' {
            return None;
        }
        // 组合串里待上屏的字母（丢掉空格/撇号这类分隔符）
        let raw: String = self
            .engine()
            .map(|e| e.get_input())
            .unwrap_or_default()
            .chars()
            .filter(|c| c.is_ascii_alphabetic())
            .collect();
        let buf = if ch == '@' {
            if raw.is_empty() {
                return None; // 没有要补全的本地部分，按普通的 @ 处理
            }
            xunyin_rime::web_mode::Buf::email(&raw)
        } else {
            if !raw.eq_ignore_ascii_case("www") {
                return None;
            }
            xunyin_rime::web_mode::Buf::url()
        };
        self.web = Some(buf);
        self.web_update(out);
        Some(true)
    }

    /// 刷新网址 / 邮箱模式：缓冲串当组合串，补全结果当叠加候选。
    fn web_update(&mut self, out: &mut Reply) {
        let Some(buf) = self.web.clone() else { return };
        let (items, comments): (Vec<String>, Vec<String>) =
            buf.candidates().into_iter().unzip();
        self.overlay = items.clone();
        self.overlay_comments = comments.clone();
        self.cand_map.clear();
        // 缓冲串就是组合串本身（Rime 里没有对应输入）
        if let Some(e) = self.engine() {
            e.clear_composition();
        }
        out.preedit = buf.text.clone();
        out.caret = buf.text.len(); // 缓冲串全是 ASCII，字节数就是字符数
        out.overlay_len = items.len();
        out.candidates = items;
        out.comments = comments;
        out.selected = 0;
    }

    /// 叠加候选的选择键（空格 = 第一项，1-9 = 第 N 项）。返回 Some 表示已处理。
    fn overlay_select(&mut self, vk: u32, out: &mut Reply) -> Option<bool> {
        if vk != 0x20
            && !(0x31..=0x39).contains(&vk)
            && !(0x61..=0x69).contains(&vk)
        {
            return None;
        }
        let composing = self.engine().map(|e| e.is_composing()).unwrap_or(false);
        // 没有叠加候选时，空格/数字仍要按“显示下标 → Rime 下标”选词：
        // 删词黑名单过滤后显示顺序会变，直接交给 Rime 会选到另一个字。
        if self.overlay.is_empty() && !composing {
            return None;
        }
        let idx = match vk {
            0x20 => 0,
            0x31..=0x39 => (vk - 0x31) as usize,
            0x61..=0x69 => (vk - 0x61) as usize,
            _ => return None,
        };
        // 数字超出当前显示候选数：**有候选**时吞掉，别交给 Rime 去选一个没显示
        // 出来的候选；**一个候选都没有**就放行 —— 否则这颗键被白白吃掉，用户在
        // 别的应用里根本打不出数字（例如组合串还没清干净的时候）。
        if vk != 0x20 && idx >= self.overlay.len() + self.cand_map.len() {
            if self.overlay.is_empty() && self.cand_map.is_empty() {
                return None;
            }
            return Some(true);
        }
        // 客户端在 key() 开头已经切好，这里沿用当前那个
        let r = self.select(self.last_client.unwrap_or(0), idx);
        if !r.consume {
            return None;
        }
        if r.commit.is_empty() {
            // 部分选词：组合串只剩没选的那部分（"寸zai" → 选完「寸」后是 "zai"），
            // 候选也换成剩下的。整份结果照搬给宿主，按键算消费，别再交给 Rime。
            if r.preedit.is_empty() {
                return None;
            }
            out.preedit = r.preedit;
            out.caret = r.caret;
            out.candidates = r.candidates;
            out.comments = r.comments;
            out.overlay_len = r.overlay_len;
            out.cand_map = r.cand_map;
            out.selected = r.selected;
            out.page = r.page;
            out.page_size = r.page_size;
            out.consume = true;
            return Some(true);
        }
        // 选词键上屏后清掉可能残留的叠加候选；联想上下文保留到下一次打字。
        if is_candidate_select_key(vk) {
            self.overlay.clear();
            self.overlay_comments.clear();
        }
        out.commit = r.commit;
        out.candidates.clear();
        out.overlay_len = 0;
        out.preedit.clear();
        Some(true)
    }
}

/// 选词上屏键：空格、主键盘/小键盘数字、回车、Tab。
fn is_candidate_select_key(vk: u32) -> bool {
    matches!(vk, 0x20 | 0x09 | 0x0D | 0x31..=0x39 | 0x61..=0x69)
}

/// 纯词（所有非空白字符都是字母/数字/汉字）：标点、符号、emoji 不算词。
fn is_pure_word(s: &str) -> bool {
    let mut any = false;
    for c in s.chars() {
        if c.is_whitespace() {
            continue;
        }
        if !c.is_alphanumeric() {
            return false;
        }
        any = true;
    }
    any
}

/// 主键盘与小键盘上的标点/符号键。
fn is_punctuation_vk(vk: u32) -> bool {
    matches!(vk, 0xBA..=0xC0 | 0xDB..=0xDF | 0x6A..=0x6F)
}

/// v 模式可接受的字符（数字与四则运算符，含小键盘）。
fn v_mode_char(vk: u32, shift: bool) -> Option<char> {
    match vk {
        0x30..=0x39 if !shift => Some((b'0' + (vk - 0x30) as u8) as char),
        0x30 if shift => Some(')'),
        0x39 if shift => Some('('),
        0x38 if shift => Some('*'),
        0xBB if shift => Some('+'),
        0xBD => Some('-'),
        0xBF => Some('/'),
        0xBE => Some('.'),
        0x35 if shift => Some('%'),
        0x60..=0x69 => Some((b'0' + (vk - 0x60) as u8) as char),
        0x6A => Some('*'),
        0x6B => Some('+'),
        0x6D => Some('-'),
        0x6E => Some('.'),
        0x6F => Some('/'),
        _ => None,
    }
}

// ---------------- 按应用记的中英状态（落盘） ----------------

/// 存放文件：用户数据目录下的 `app_modes.json`（内容很小，改了直接整份重写）。
fn app_modes_path() -> std::path::PathBuf {
    xunyin_rime::user_data_dir().join("app_modes.json")
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 超过一周没见过的记录就丢掉（应用不再使用 / 不认识的 pid 会堆起来）。
const APP_MODE_TTL_MS: u64 = 7 * 24 * 3600 * 1000;

/// 规整宿主 exe 名：只留文件名、小写、限长（服务端不该无条件信任宿主传来的字符串）。
fn sanitize_app_name(raw: &str) -> String {
    let base = raw
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(raw)
        .trim()
        .to_string();
    let mut out = String::new();
    for c in base.chars() {
        if c.is_alphanumeric() || c == '.' || c == '-' || c == '_' || c == ' ' {
            out.push(c);
        }
        if out.chars().count() >= 64 {
            break;
        }
    }
    out.to_lowercase()
}

fn load_app_modes() -> HashMap<String, (bool, u64)> {
    let Ok(text) = std::fs::read_to_string(app_modes_path()) else {
        return HashMap::new();
    };
    // 形如 {"wps.exe": [true, 1760000000000]}；解析失败就当空的（不值得为它报错）
    match serde_json::from_str::<HashMap<String, (bool, u64)>>(&text) {
        Ok(m) => m
            .into_iter()
            .filter(|(_, (_, t))| now_ms().saturating_sub(*t) < APP_MODE_TTL_MS)
            .collect(),
        Err(e) => {
            crate::log(format!("app_modes.json 解析失败（忽略）：{e}"));
            HashMap::new()
        }
    }
}

fn save_app_modes(modes: &HashMap<String, (bool, u64)>) {
    let m: HashMap<String, (bool, u64)> = modes
        .iter()
        .filter(|(_, (_, t))| now_ms().saturating_sub(*t) < APP_MODE_TTL_MS)
        .map(|(k, v)| (k.clone(), *v))
        .collect();
    let Ok(text) = serde_json::to_string(&m) else {
        return;
    };
    let p = app_modes_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&p, text);
}

/// 把（新装的）方案补进 scheme 清单；重载/重建索引前都先跑一遍。
fn sync_scheme_list() {
    let (shared, user) = data_dirs();
    let page_size = xunyin_rime::config::load_config().input.page_size;
    if let Ok(true) = xunyin_rime::schema_list::sync_default_patch(&shared, &user, page_size) {
        crate::log("已把新装的方案补进 scheme 清单");
    }
}

/// 引擎数据目录（与 DLL、设置中心一致）。
pub(crate) fn data_dirs() -> (std::path::PathBuf, std::path::PathBuf) {
    let user = xunyin_rime::user_data_dir();
    if let Ok(p) = std::env::var("XUNYIN_SHARED_DATA") {
        return (std::path::PathBuf::from(p), user);
    }
    // 服务 exe 与 DLL 同目录（安装布局 <安装目录>\tsf\），逐级向上找 rime\data
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let mut cur = Some(dir.to_path_buf());
            for _ in 0..5 {
                let Some(d) = cur else { break };
                let cand = d.join("rime").join("data");
                if cand.join("default.yaml").exists() {
                    return (cand, user);
                }
                let dev = d.join("xunyin-ime").join("rime").join("data");
                if dev.join("default.yaml").exists() {
                    return (dev, user);
                }
                cur = d.parent().map(|p| p.to_path_buf());
            }
        }
    }
    (std::path::PathBuf::from("rime").join("data"), user)
}

/// 应用共享配置到引擎（默认方案 + 输入选项）。
fn apply_config(eng: &mut RimeEngine) {
    let cfg = xunyin_rime::config::load_config();
    let schema = std::env::var("XUNYIN_DEFAULT_SCHEMA").unwrap_or_else(|_| cfg.input.schema.clone());
    eng.set_default_schema(&schema);
    eng.set_default_options(vec![
        ("full_shape".into(), cfg.input.full_shape),
        ("ascii_punct".into(), cfg.input.ascii_punct),
        ("ascii_mode".into(), cfg.input.ascii_mode),
        ("simplification".into(), true),
        // librime 1.19.0 新增：隐私模式下上屏不学习用户词库（仍可读取已有词典）。
        ("private_mode".into(), cfg.input.private_mode),
    ]);
}

/// 把 librime 1.19.0 的日志回调转写进服务日志（svc.log）。
fn forward_rime_log(msg: &str) {
    crate::log(format!("{msg}"));
}


/// 过滤掉字体画不出来的候选（注释一起挪动）。
///
/// GDI 遇到字体里没有的字形时不报错、也不画方框，而是什么都不画：候选框里就是
/// 一条空白选项，点下去却上屏一个看不见的字。与其显示一个谁也看不懂的空行，
/// 不如不列出来。
fn retain_readable(texts: &mut Vec<String>, comments: &mut Vec<String>, family: &str) {
    let mut i = 0;
    while i < texts.len() {
        if xunyin_rime::glyph::readable(family, &texts[i]) {
            i += 1;
        } else {
            texts.remove(i);
            if i < comments.len() {
                comments.remove(i);
            }
        }
    }
}

#[cfg(test)]
mod privacy_tests {
    use super::*;
    use std::time::Instant;

    /// 隐私模式必须同时挡住单词联想和两词上下文预测的写入；
    /// 关闭隐私模式后同样的行为立即恢复。
    #[test]
    fn private_mode_blocks_assoc_and_prediction_learning() {
        let mut l = Logic::new();
        let mut cfg = xunyin_rime::XunyinConfig::default();
        cfg.input.enable_assoc = true;
        cfg.input.enable_sentence_predict = true;
        cfg.input.private_mode = true;

        let prev = "测qz";
        let second = "甲测";
        let commit = "乙测";
        let private_ctx = format!("{second} {prev}");
        // 隐私模式下：已有表只读，不新学单词关系或上下文关系
        l.second_last_commit = Some(second.to_string());
        l.last_commit = Some((prev.to_string(), Instant::now()));
        l.record_commit(commit, &cfg);
        assert!(!assoc::followers(prev).iter().any(|w| w == commit));
        assert!(!assoc::followers(&private_ctx).iter().any(|w| w == commit));

        // 关闭隐私模式：同一序列会写入两层关系
        cfg.input.private_mode = false;
        l.second_last_commit = Some(second.to_string());
        l.last_commit = Some((prev.to_string(), Instant::now()));
        l.record_commit(commit, &cfg);
        assert!(assoc::followers(prev).iter().any(|w| w == commit));
        assert!(assoc::followers(&private_ctx).iter().any(|w| w == commit));
    }

    /// 只开启「长句预测」、关闭「词语联想」时，不应写入单词联想记录。
    #[test]
    fn prediction_only_does_not_write_single_word_assoc() {
        let mut l = Logic::new();
        let mut cfg = xunyin_rime::XunyinConfig::default();
        cfg.input.enable_assoc = false;
        cfg.input.enable_sentence_predict = true;
        cfg.input.private_mode = false;
        let prev = "丙qz";
        let second = "丁测";
        let commit = "戊测";
        l.second_last_commit = Some(second.to_string());
        l.last_commit = Some((prev.to_string(), Instant::now()));
        l.record_commit(commit, &cfg);
        assert!(!assoc::followers(prev).iter().any(|w| w == commit));
        let ctx = format!("{second} {prev}");
        assert!(assoc::followers(&ctx).iter().any(|w| w == commit));
    }
}
