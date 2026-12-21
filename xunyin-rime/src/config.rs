//! 迅音输入法共享配置。
//!
//! 配置存于 `%APPDATA%\com.xunyin.ime\config.json`，
//! 由 TSF 输入服务（读取）与原生设置中心（读写）共用。

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

/// 输入行为配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputConfig {
    /// 默认输入方案（schema_id）。
    pub schema: String,
    /// 全角/半角：true=全角，false=半角。
    pub full_shape: bool,
    /// 中英标点：true=英文标点。
    pub ascii_punct: bool,
    /// 中英模式：true=英文（直接上屏）。
    pub ascii_mode: bool,
    /// 每页候选数。
    pub page_size: u32,
    /// 候选提示音（预留，默认关闭）。
    pub beep: bool,
    /// 自定义中文标点：按键字符 → 上屏文本。
    ///
    /// 仅在**中文标点**模式（`ascii_punct = false`）下生效；命中的按键不再交给
    /// Rime 的 punctuator，而是先上屏当前组合、再上屏这里配置的文本。
    /// 留空（默认）即完全沿用 Rime 内置标点表。
    pub punct_map: Vec<PunctPair>,
    /// 回车键行为：`commit`=把拼音原样上屏（默认，与 Shift 一致）｜
    /// `clear`=丢弃当前输入｜`newline`=丢弃输入并换行（把回车交给宿主）。
    pub enter_behavior: String,
    /// 中英切换键：`shift`=裸按 Shift（默认）｜`ctrl_space`=Ctrl+空格｜`none`=关闭。
    pub toggle_key: String,
    /// 拼音音节分隔符：`'`（默认）｜`-`｜`,`｜空格｜空字符串（不显示分隔）。
    pub pinyin_separator: String,
    /// 用户词典自学习（记新词 / 调频）总开关。
    pub enable_user_dict: bool,
    /// 删词键：`ctrl_digit`=Ctrl+数字 删掉当前页第 N 个候选（默认）｜`off`=关闭。
    pub delete_key: String,
    /// 词语联想（本地学习：记住你打出某个词后常跟着打的词）。
    pub enable_assoc: bool,
    /// 快捷输入：日期 `rq` / 时间 `sj` / 星期 `xq` / `v` 模式（数字转换与计算）。
    pub enable_quick_input: bool,
    /// 候选来源：Emoji 候选（`emoji` 翻译器）。
    pub enable_emoji: bool,
    /// 候选来源：英文单词 / 中英混输（`melt_eng` + `cn_en` 翻译器）。
    pub enable_english: bool,
    /// 候选来源：自定义短语（`custom_phrase` 翻译器）。
    pub enable_custom_phrase: bool,
    /// 中英状态按应用分别记忆：true=每个应用各记各的（默认）｜false=所有应用统一。
    ///
    /// 输入逻辑搬进常驻服务后，所有应用共用同一个 librime 会话；打开这个开关
    /// 就等于把"每个应用一份中英状态"的旧行为补回来（服务按宿主进程 pid 记账）。
    pub per_app_mode: bool,
    /// 隐私模式（librime 1.19.0 新增的 `private_mode` 会话选项）：true=上屏时
    /// 跳过用户词典学习（不记新词、不调整词频），适合临时输入敏感内容；
    /// 已有用户词典仍可正常读取用于候选。默认关闭。
    pub private_mode: bool,
    /// 可选模糊音（默认全关）：`zh_z`/`ch_c`/`sh_s`/`n_l`/`f_h`/`r_l`/`an_ang`/`en_eng`/`in_ing`。
    /// 通过生成的方案补丁追加到 `speller/algebra/+`，只在需要时写文件。
    pub fuzzy: Vec<String>,
    /// 长句预测：根据最近上屏上下文预测下一段常用短语。
    pub enable_sentence_predict: bool,
    /// 长句纠错：对重复字母等常见输入做一次受控纠错查询。
    pub enable_correction: bool,
    /// 热词与场景词库。
    pub enable_hotwords: bool,
    /// 场景：`general`（默认）/`office`/`dev`/`chat`/`game`。
    pub scene: String,
}

/// 模糊音选项：显示名、说明与追加到 Rime `speller/algebra/+` 的规则。
pub const FUZZY_OPTIONS: [(&str, &str, &[&str]); 9] = [
    ("zh_z", "zh / z", &["derive/^zh/z/"]),
    ("ch_c", "ch / c", &["derive/^ch/c/"]),
    ("sh_s", "sh / s", &["derive/^sh/s/"]),
    ("n_l", "n / l", &["derive/^n/l/", "derive/^l/n/"]),
    ("f_h", "f / h", &["derive/^f/h/", "derive/^h/f/"]),
    ("r_l", "r / l", &["derive/^r/l/", "derive/^l/r/"]),
    ("an_ang", "an / ang", &["derive/an$/ang/", "derive/ang$/an/"]),
    ("en_eng", "en / eng", &["derive/en$/eng/", "derive/eng$/en/"]),
    ("in_ing", "in / ing", &["derive/in$/ing/", "derive/ing$/in/"]),
];

/// 小鹤双拼方案里 `speller/algebra` 会先把全拼转成双拼键位，
/// 末尾追加的全拼模糊规则匹配不到，这里按双拼键位给出等价规则。
const FLYPY_FUZZY_OPTIONS: [(&str, &str, &[&str]); 9] = [
    ("zh_z", "zh / z", &["derive/^v/z/"]),
    ("ch_c", "ch / c", &["derive/^i/c/"]),
    ("sh_s", "sh / s", &["derive/^u/s/"]),
    ("n_l", "n / l", &["derive/^n/l/", "derive/^l/n/"]),
    ("f_h", "f / h", &["derive/^f/h/", "derive/^h/f/"]),
    ("r_l", "r / l", &["derive/^r/l/", "derive/^l/r/"]),
    ("an_ang", "an / ang", &["derive/j$/h/", "derive/h$/j/"]),
    ("en_eng", "en / eng", &["derive/f$/g/", "derive/g$/f/"]),
    ("in_ing", "in / ing", &["derive/b$/k/", "derive/k$/b/"]),
];

/// 场景词库列表：(id, 显示名)。
pub const SCENE_OPTIONS: [(&str, &str); 5] = [
    ("general", "通用"),
    ("office", "办公"),
    ("dev", "开发"),
    ("chat", "聊天"),
    ("game", "游戏"),
];

/// 一条自定义标点映射。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PunctPair {
    /// 按键：单个 ASCII 字符（如 "," "." "?" ";" "[" "]" "~" 等）。
    pub key: String,
    /// 上屏文本（可多字，如 "——" 或 "……"）。
    pub out: String,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            schema: "xunyin_rich".into(),
            // 中文输入默认全角（标点/空格全宽），英文（ascii_mode）天然半角。
            full_shape: true,
            ascii_punct: false,
            ascii_mode: false,
            page_size: 5,
            beep: false,
            punct_map: Vec::new(),
            enter_behavior: "commit".into(),
            toggle_key: "shift".into(),
            pinyin_separator: "'".into(),
            enable_user_dict: true,
            delete_key: "ctrl_digit".into(),
            enable_assoc: true,
            enable_quick_input: true,
            enable_emoji: true,
            enable_english: true,
            enable_custom_phrase: true,
            per_app_mode: true,
            private_mode: false,
            fuzzy: Vec::new(),
            enable_sentence_predict: true,
            enable_correction: true,
            enable_hotwords: true,
            scene: "general".into(),
        }
    }
}


impl InputConfig {
    /// 查自定义标点：命中返回 Some(输出文本)；未命中/空配置返回 None（走 Rime 内置）。
    pub fn punct_lookup(&self, key: char) -> Option<String> {
        if self.punct_map.is_empty() {
            return None;
        }
        let mut k = String::new();
        k.push(key);
        self.punct_map
            .iter()
            .find(|p| p.key == k)
            .map(|p| p.out.clone())
    }

    /// 有效分隔符（非法值一律回退默认 `'`）。
    pub fn separator(&self) -> &'static str {
        match self.pinyin_separator.as_str() {
            "-" => "-",
            "," => ",",
            " " => " ",
            "" => "",
            _ => "'",
        }
    }

    /// 模糊音规则（按勾选项顺序去重展开）。
    pub fn fuzzy_rules(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        let table: &[(&str, &str, &[&str]); 9] = if self.schema.to_ascii_lowercase().contains("flypy") {
            &FLYPY_FUZZY_OPTIONS
        } else {
            &FUZZY_OPTIONS
        };
        for (id, _, rules) in table {
            if self.fuzzy.iter().any(|f| f == id) {
                for r in *rules {
                    if !out.contains(r) {
                        out.push(*r);
                    }
                }
            }
        }
        out
    }

    /// 生成 `<schema>.custom.yaml` 的内容（用户词典开关 + 候选来源 + 可选模糊音）。
    ///
    /// 模糊音用 `speller/algebra/+` 追加，绝不用 `speller/algebra:` 整体替换，
    /// 否则会丢掉方案自带的全部缩写/容错规则。
    pub fn schema_patch_yaml(&self) -> Option<String> {
        let sources_default =
            self.enable_emoji && self.enable_english && self.enable_custom_phrase;
        let fuzzy_rules = self.fuzzy_rules();
        if self.enable_user_dict && sources_default && fuzzy_rules.is_empty() {
            return None; // 无需补丁
        }
        let mut s = String::from("# 由迅音输入法设置中心生成；手工修改会在下次保存设置时被覆盖。\npatch:\n");
        if !self.enable_user_dict {
            s.push_str("  translator/enable_user_dict: false\n");
        }
        // 候选来源开关：Rime 的 patch 对列表是整体替换，这里按当前开关重建完整列表
        if !sources_default {
            s.push_str("  engine/translators:\n");
            s.push_str("    - punct_translator\n");
            s.push_str("    - script_translator\n");
            if self.enable_custom_phrase {
                s.push_str("    - table_translator@custom_phrase\n");
            }
            // 导入词库通道不受候选来源开关影响：导入的词必须一直在
            s.push_str("    - table_translator@import_dict\n");
            if self.enable_english {
                s.push_str("    - table_translator@melt_eng\n");
                s.push_str("    - table_translator@cn_en\n");
            }
            if self.enable_emoji {
                s.push_str("    - table_translator@emoji\n");
            }
        }
        if !fuzzy_rules.is_empty() {
            s.push_str("  speller/algebra/+:\n");
            for rule in fuzzy_rules {
                s.push_str("    - ");
                s.push_str(rule);
                s.push('\n');
            }
        }
        Some(s)
    }
}

/// 候选窗外观配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    /// 候选文字字号（pt）。
    pub font_size: u32,
    /// 主题："light" | "dark" | "custom"。
    pub theme: String,
    /// 主色调（选中高亮）。
    pub accent: String,
    /// 背景色。
    pub bg: String,
    /// 正文颜色。
    pub text: String,
    /// 选中项背景色。
    pub selected_bg: String,
    /// 选中项文字颜色。
    pub selected_text: String,
    /// 注释（拼音）颜色。
    pub comment: String,
    /// 边框颜色。
    pub border: String,
    /// 圆角半径（px，仅自绘候选窗使用）。
    pub corner_radius: u32,
    /// 窗口不透明度（0-100）。
    pub opacity: u8,
    /// 是否在候选窗显示序号。
    pub show_index: bool,
    /// 是否显示右下角状态栏。
    pub show_status_bar: bool,
    /// 候选窗排列：`vertical`=竖排（默认）｜`horizontal`=横排。
    pub layout: String,
    /// 候选窗位置：`caret`=跟随光标（默认）｜`fixed`=固定右下角（贴状态栏上方）。
    pub follow_mode: String,
    /// 候选窗字体族（默认微软雅黑 UI）。
    pub font_family: String,
    /// 是否显示候选注释（拼音/来源等）。
    pub show_comment: bool,
    /// 候选窗左右内边距（逻辑像素，按显示器 DPI 缩放）。
    pub cand_pad_x: u32,
    /// 候选窗上下内边距（逻辑像素）。
    pub cand_pad_y: u32,
    /// 候选窗最小宽度（逻辑像素）。
    pub cand_min_width: u32,
    /// 横排候选窗各项之间的间距（逻辑像素）。
    pub cand_gap: u32,
    /// 状态栏距工作区右下角的边距（逻辑像素）。
    pub bar_margin: u32,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            font_size: 13,
            theme: "light".into(),
            accent: "#2A6FDB".into(),
            bg: "#FFFFFF".into(),
            text: "#222222".into(),
            selected_bg: "#2A6FDB".into(),
            selected_text: "#FFFFFF".into(),
            comment: "#999999".into(),
            border: "#C8C8C8".into(),
            corner_radius: 6,
            opacity: 100,
            show_index: true,
            show_status_bar: true,
            layout: "vertical".into(),
            follow_mode: "caret".into(),
            font_family: "Microsoft YaHei UI".into(),
            show_comment: true,
            cand_pad_x: 10,
            cand_pad_y: 3,
            cand_min_width: 110,
            cand_gap: 18,
            bar_margin: 8,
        }
    }
}

/// 词库配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DictConfig {
    /// 自定义短语文件名（位于用户数据目录）。
    pub custom_phrase_file: String,
}

impl Default for DictConfig {
    fn default() -> Self {
        Self {
            custom_phrase_file: "custom_phrase.txt".into(),
        }
    }
}

/// 云端能力配置。默认全部关闭：不联网、不上传任何本地词库/统计。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CloudConfig {
    /// 云端能力总开关；关闭时任何组件都不得发起云端请求。
    pub enabled: bool,
    /// 云端热词清单地址（可选，开启并配置后才会拉取）。
    pub hotwords_url: String,
    /// 是否允许拉取云端热词（需同时开启 `enabled`）。
    pub pull_hotwords: bool,
}

impl Default for CloudConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            hotwords_url: String::new(),
            pull_hotwords: false,
        }
    }
}

/// 端到端加密同步配置。默认关闭；口令绝不写入 config.json。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncConfig {
    /// 是否启用加密同步（文件夹/网盘目录）。
    pub enabled: bool,
    /// 同步目录；留空时使用 `<user_data_dir>/sync`。
    pub dir: String,
    /// 设备显示名，写入同步包用于诊断。
    pub device_name: String,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            dir: String::new(),
            device_name: String::new(),
        }
    }
}

/// 顶层配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct XunyinConfig {
    pub input: InputConfig,
    pub appearance: AppearanceConfig,
    pub dict: DictConfig,
    pub cloud: CloudConfig,
    pub sync: SyncConfig,
    /// 配置版本。
    pub version: u32,
}

impl Default for XunyinConfig {
    fn default() -> Self {
        Self {
            input: InputConfig::default(),
            appearance: AppearanceConfig::default(),
            dict: DictConfig::default(),
            cloud: CloudConfig::default(),
            sync: SyncConfig::default(),
            version: 1,
        }
    }
}

/// 用户数据目录（词库、配置、日志、皮肤都在这儿，TSF 引擎与设置中心共用）。
///
/// 两个来源，按优先级：
/// 1. **安装器写下的数据目录**：装的时候如果选了"自定义/跟随安装位置的 Data 目录"，
///    安装器会把绝对路径写进 `%LOCALAPPDATA%\com.xunyin.ime\datadir.conf`（清单里声明
///    `[datadir] conf_file` 才有这一步）。安装时选的位置必须在这里被认，否则用户看到的
///    "装在 D 盘"就是假的 —— 数据仍会跑到 C 盘的 AppData。
/// 2. 默认 `%APPDATA%\com.xunyin.ime`：开发布局与没写过配置的老安装都走这条。
pub fn user_data_dir() -> PathBuf {
    if let Some(dir) = installed_data_dir() {
        return dir;
    }
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("com.xunyin.ime")
}

/// 安装期写下的数据目录（`datadir.conf` 的内容）。只读一次并缓存：
/// 进程活着的时候不会去换数据目录（换了也要重开应用才看得到）。
fn installed_data_dir() -> Option<PathBuf> {
    static CACHE: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| {
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .and_then(|base| read_data_dir_conf(&base))
        })
        .clone()
}

/// 从 `%LOCALAPPDATA%\com.xunyin.ime\datadir.conf` 里读安装期选定的数据目录。
/// （安装器按 wind-installer 的约定把 conf 写在这个位置。）
fn read_data_dir_conf(local_appdata: &std::path::Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(local_appdata.join("com.xunyin.ime").join("datadir.conf")).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(PathBuf::from(trimmed))
}

/// 配置文件路径。
pub fn config_path() -> PathBuf {
    user_data_dir().join("config.json")
}

/// 把「自学习 / 候选来源」同步进用户目录的 `<schema>.custom.yaml`。
///
/// 这是**唯一的写入口**：设置中心保存设置、状态栏菜单、服务启动自检都走这里，
/// 免得三处各写一份、迟早写歪。
///
/// 只维护 `# >>> xunyin-managed` / `# <<< xunyin-managed` 之间的区块，
/// 用户自己写在该区块外的内容一律保留，不再整份覆盖或删除用户的
/// `<schema>.custom.yaml`。返回是否真的改了文件（调用方据此决定重建索引）。
pub fn sync_schema_patch(cfg: &XunyinConfig) -> Result<bool, String> {
    sync_schema_patch_in(cfg, &user_data_dir())
}

const MANAGED_START: &str = "# >>> xunyin-managed";
const MANAGED_END: &str = "# <<< xunyin-managed";
const LEGACY_HEADER: &str = "# 由迅音输入法设置中心生成";

/// 去掉文件里由我们维护的区块；返回区块外的用户内容。
fn strip_managed_block(text: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed == MANAGED_START {
            inside = true;
            continue;
        }
        if trimmed == MANAGED_END {
            inside = false;
            continue;
        }
        if !inside {
            out.push_str(line);
        }
    }
    out
}

/// [`sync_schema_patch`] 的实现：显式给用户目录，便于单元测试（不碰 %APPDATA%）。
fn sync_schema_patch_in(cfg: &XunyinConfig, user_dir: &std::path::Path) -> Result<bool, String> {
    let schema_id = cfg.input.schema.trim();
    if schema_id.is_empty() {
        return Ok(false);
    }
    let file = user_dir.join(format!("{schema_id}.custom.yaml"));
    let current = fs::read_to_string(&file).unwrap_or_default();
    let existed = file.exists();
    // 旧版本整份生成的文件以固定头开头：整份视为受管内容；否则只剥掉受管区块，
    // 其余（用户手写 patch）原样保留。
    let outside = if current.starts_with(LEGACY_HEADER) && !current.contains(MANAGED_START) {
        String::new()
    } else {
        strip_managed_block(&current)
    };
    let generated = cfg.input.schema_patch_yaml();
    let next = match generated {
        Some(content) => {
            // 补丁块内不能出现第二个顶层 `patch:`（那会破坏 YAML），
            // 只把键值插到现有 `patch:` 段落下，或新建 `patch:`。
            let mut managed = String::new();
            managed.push_str(MANAGED_START);
            managed.push('\n');
            for line in content.lines() {
                if line.trim() == "patch:" || line.trim_start().starts_with("# 由迅音输入法设置中心生成") {
                    continue;
                }
                managed.push_str(line);
                managed.push('\n');
            }
            managed.push_str(MANAGED_END);
            managed.push('\n');
            let mut s = outside.trim_end().to_string();
            if !s.lines().any(|l| l.trim_end() == "patch:" && !l.starts_with(' ')) {
                if !s.is_empty() {
                    s.push('\n');
                }
                s.push_str("patch:\n");
                s.push_str(&managed);
                s
            } else {
                let mut out = String::new();
                let mut inserted = false;
                for chunk in format!("{s}\n").split_inclusive('\n') {
                    out.push_str(chunk);
                    if !inserted && chunk.trim_end_matches(['\r', '\n']) == "patch:" {
                        out.push_str(&managed);
                        inserted = true;
                    }
                }
                out
            }
        }
        None => outside,
    };
    if existed && next == current {
        return Ok(false);
    }
    if next.trim().is_empty() {
        if existed {
            fs::remove_file(&file).map_err(|e| e.to_string())?;
            return Ok(true);
        }
        return Ok(false);
    }
    crate::fsutil::write_atomic(&file, next.as_bytes()).map_err(|e| e.to_string())?;
    Ok(true)
}

/// 从磁盘读取配置；文件不存在或损坏时返回默认值。
pub fn load_config() -> XunyinConfig {
    match fs::read_to_string(config_path()) {
        Ok(s) => serde_json::from_str(&s).unwrap_or_default(),
        Err(_) => XunyinConfig::default(),
    }
}

/// 写入配置（原子替换）。
pub fn save_config(cfg: &XunyinConfig) -> std::io::Result<()> {
    let data = serde_json::to_string_pretty(cfg).map_err(std::io::Error::other)?;
    crate::fsutil::write_atomic(&config_path(), data.as_bytes())
}

/// 带缓存的配置读取（用于 TSF 高频路径）：
/// 仅在文件修改后重新解析，最多每 1 秒检查一次。
pub struct CachedConfig {
    last_check: Mutex<(std::time::SystemTime, XunyinConfig)>,
}

impl CachedConfig {
    pub fn new() -> Self {
        Self {
            last_check: Mutex::new((std::time::UNIX_EPOCH, XunyinConfig::default())),
        }
    }

    pub fn get(&self) -> XunyinConfig {
        let mut guard = match self.last_check.lock() {
            Ok(g) => g,
            Err(_) => return XunyinConfig::default(),
        };
        let now = std::time::SystemTime::now();
        if now
            .duration_since(guard.0)
            .map(|d| d.as_secs() < 1)
            .unwrap_or(true)
        {
            return guard.1.clone();
        }
        let cfg = load_config();
        guard.0 = now;
        guard.1 = cfg.clone();
        cfg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试用工作目录：不要用系统 Temp（部分环境的 Temp 对沙箱进程只读）。
    fn test_base(name: &str) -> PathBuf {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        base
    }

    /// 安装器写下的数据目录必须被认：否则安装时选的 `D:\...\Data` 是摆设，
    /// 数据仍旧跑回 C 盘 AppData（用户在实机安装里踩过这个坑）。
    #[test]
    fn reads_installed_data_dir_conf() {
        let base = test_base("xunyin-cfgtest");
        let dir = base.join("com.xunyin.ime");
        std::fs::create_dir_all(&dir).unwrap();

        // 没有 conf：回退默认（返回 None）
        assert!(read_data_dir_conf(&base).is_none());

        // 有 conf：认绝对路径，并去掉首尾空白（安装器写的是裸路径，没有换行也行）
        let want = base.join("Data");
        std::fs::write(dir.join("datadir.conf"), format!("  {}\r\n", want.display())).unwrap();
        assert_eq!(read_data_dir_conf(&base), Some(want));

        // 空文件当没写（不与"数据目录 = 当前目录"混淆）
        std::fs::write(dir.join("datadir.conf"), "   \n").unwrap();
        assert!(read_data_dir_conf(&base).is_none());

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 旧版配置文件（没有 punct_map 字段）必须能反序列化 —— 否则升级后设置会全丢。
    #[test]
    fn old_config_without_punct_map_still_parses() {
        let json = r#"{
            "input": {
                "schema": "xunyin_rich",
                "full_shape": true,
                "ascii_punct": false,
                "ascii_mode": false,
                "simplification": true,
                "page_size": 6,
                "beep": false
            },
            "appearance": {},
            "dict": {},
            "version": 1
        }"#;
        let cfg: XunyinConfig = serde_json::from_str(json).expect("旧配置应能解析");
        assert_eq!(cfg.input.page_size, 6);
        assert!(cfg.input.punct_map.is_empty(), "缺失字段应回落到空表");
        assert!(cfg.input.punct_lookup(',').is_none());
    }

    /// 自定义标点：序列化往返后仍可查到；未命中返回 None（走 Rime 内置标点表）。
    #[test]
    fn punct_map_roundtrip_and_lookup() {
        let mut cfg = XunyinConfig::default();
        cfg.input.punct_map = vec![
            PunctPair {
                key: ",".into(),
                out: "，".into(),
            },
            PunctPair {
                key: "-".into(),
                out: "——".into(),
            },
        ];
        let json = serde_json::to_string(&cfg).expect("序列化");
        let back: XunyinConfig = serde_json::from_str(&json).expect("反序列化");
        assert_eq!(back.input.punct_lookup(',').as_deref(), Some("，"));
        assert_eq!(back.input.punct_lookup('-').as_deref(), Some("——"));
        assert!(back.input.punct_lookup('.').is_none());
    }

    /// 新增字段同样必须向后兼容（旧 config.json 里没有它们）。
    #[test]
    fn new_input_fields_default_on_old_config() {
        let json = r#"{ "input": { "schema": "xunyin_rich" }, "version": 1 }"#;
        let cfg: XunyinConfig = serde_json::from_str(json).expect("旧配置应能解析");
        assert_eq!(cfg.input.enter_behavior, "commit");
        assert_eq!(cfg.input.toggle_key, "shift");
        assert_eq!(cfg.input.separator(), "'");
        assert!(cfg.input.enable_user_dict);
        assert!(cfg.appearance.show_status_bar);
    }

    /// 分隔符：非法值回退默认，空串表示不显示分隔。
    #[test]
    fn separator_normalization() {
        let mut cfg = InputConfig::default();
        cfg.pinyin_separator = "-".into();
        assert_eq!(cfg.separator(), "-");
        cfg.pinyin_separator = "".into();
        assert_eq!(cfg.separator(), "");
        cfg.pinyin_separator = "？？".into();
        assert_eq!(cfg.separator(), "'");
    }

    /// 自学习开启 + 候选来源默认 = 不需要补丁；否则补丁只写开关，**不再写 algebra**
    /// （口音规则已整个移除，读音只认随包方案里的标准音）。
    #[test]
    fn schema_patch_yaml_content() {
        let mut cfg = InputConfig::default();
        assert!(cfg.schema_patch_yaml().is_none(), "无需补丁时不应写文件");

        cfg.enable_user_dict = false;
        let yaml = cfg.schema_patch_yaml().expect("应生成补丁");
        assert!(yaml.contains("translator/enable_user_dict: false"));
        assert!(!yaml.contains("speller/algebra"), "不再写读音规则");

        cfg.enable_user_dict = true;
        cfg.enable_emoji = false;
        let yaml = cfg.schema_patch_yaml().expect("应生成补丁");
        assert!(yaml.contains("engine/translators:"));
        assert!(yaml.contains("table_translator@import_dict"), "导入词库通道要一直在");
        assert!(!yaml.contains("table_translator@emoji"), "关掉的来源不该出现");
        assert!(!yaml.contains("speller/algebra"), "不再写读音规则");
    }

    /// 只管理自己的区块：用户手写的 `.custom.yaml` 必须保留；区块删掉后恢复原样，
    /// 内容一致时不重写（不触发重建）。
    #[test]
    fn sync_schema_patch_writes_and_removes() {
        let base_dir = test_base("xunyin-patch-test");
        let user = base_dir.join("user");
        std::fs::create_dir_all(&user).unwrap();

        let mut cfg = XunyinConfig::default();
        cfg.input.schema = "t".into();

        // 1) 用户手写的 patch：不需要补丁时原样保留
        let user_text = "patch:\n  speller/algebra:\n    - derive/^n/l/\n";
        std::fs::write(
            user.join("t.custom.yaml"),
            user_text,
        )
        .unwrap();
        assert!(!sync_schema_patch_in(&cfg, &user).unwrap(), "用户内容不应被改写");
        assert_eq!(std::fs::read_to_string(user.join("t.custom.yaml")).unwrap(), user_text);
        assert!(!sync_schema_patch_in(&cfg, &user).unwrap(), "再同步不应有变化");

        // 2) 需要补丁（关掉自学习）→ 追加受管区块，用户内容仍在
        cfg.input.enable_user_dict = false;
        assert!(sync_schema_patch_in(&cfg, &user).unwrap(), "应写入补丁");
        let text = std::fs::read_to_string(user.join("t.custom.yaml")).unwrap();
        assert!(text.contains("derive/^n/l/"), "用户原有内容被覆盖：{text}");
        assert!(text.contains("# >>> xunyin-managed"), "缺少受管区块标记：{text}");
        assert!(text.contains("enable_user_dict: false"), "补丁内容不对：{text}");
        let managed = text
            .split("# >>> xunyin-managed")
            .nth(1)
            .and_then(|s| s.split("# <<< xunyin-managed").next())
            .unwrap_or("");
        assert!(!managed.contains("speller/algebra"), "受管补丁里不该有读音规则：{text}");
        assert_eq!(text.matches("patch:").count(), 1, "不能出现重复 patch 段：{text}");

        // 3) 内容没变 → 不重写（不触发重建索引）
        assert!(!sync_schema_patch_in(&cfg, &user).unwrap(), "内容一致时不应重写");

        // 4) 打开自学习 → 只删受管区块，用户内容恢复
        cfg.input.enable_user_dict = true;
        assert!(sync_schema_patch_in(&cfg, &user).unwrap(), "应移除受管区块");
        assert_eq!(std::fs::read_to_string(user.join("t.custom.yaml")).unwrap(), user_text);

        // 5) 旧版本整份生成的文件（带固定头）可以被清理
        std::fs::write(
            user.join("t.custom.yaml"),
            format!("{LEGACY_HEADER}\npatch:\n  translator/enable_user_dict: false\n"),
        )
        .unwrap();
        assert!(sync_schema_patch_in(&cfg, &user).unwrap(), "旧生成文件应被清理");
        assert!(!user.join("t.custom.yaml").exists());

        let _ = std::fs::remove_dir_all(&base_dir);
    }

    /// 老配置里可能还带着 `fuzzy` 字段：反序列化必须照常成功，并且重新生效。
    #[test]
    fn old_config_with_fuzzy_field_still_parses() {
        let json = r#"{
            "input": { "schema": "xunyin_rich", "fuzzy": ["n_l", "zh_z"], "page_size": 9 },
            "appearance": {}, "dict": {}, "version": 1
        }"#;
        let cfg: XunyinConfig = serde_json::from_str(json).expect("老配置应能反序列化");
        assert_eq!(cfg.input.page_size, 9, "其他字段不能被带丢");
        assert_eq!(cfg.input.schema, "xunyin_rich");
        assert_eq!(cfg.input.fuzzy, vec!["n_l", "zh_z"]);
    }

    #[test]
    fn fuzzy_rules_append_without_replacing_algebra() {
        let mut cfg = InputConfig::default();
        cfg.fuzzy = vec!["zh_z".into(), "n_l".into(), "zh_z".into(), "unknown".into()];
        let yaml = cfg.schema_patch_yaml().expect("模糊音应生成补丁");
        assert!(yaml.contains("speller/algebra/+:"), "{yaml}");
        assert!(!yaml.contains("speller/algebra:"), "不能用整体替换：{yaml}");
        assert!(yaml.contains("derive/^zh/z/"));
        assert!(yaml.contains("derive/^n/l/"));
        assert!(yaml.contains("derive/^l/n/"));
        assert_eq!(yaml.matches("derive/^zh/z/").count(), 1, "规则应去重");
        assert!(!yaml.contains("unknown"));
    }

    #[test]
    fn cloud_and_sync_are_private_by_default() {
        let cfg = XunyinConfig::default();
        assert!(!cfg.cloud.enabled);
        assert!(!cfg.cloud.pull_hotwords);
        assert!(cfg.cloud.hotwords_url.is_empty());
        assert!(!cfg.sync.enabled);
        assert!(cfg.sync.dir.is_empty());
        assert!(cfg.input.fuzzy.is_empty());
        assert_eq!(cfg.input.scene, "general");
    }
}
