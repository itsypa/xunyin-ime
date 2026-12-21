# 迅音输入法 (Xunyin IME)

基于 Windows TSF 与 [Rime/librime](https://github.com/rime/librime) 的中文输入法：
系统级集成、本地运行、无广告无遥测，界面与交互对标搜狗输入法。

- 只支持 **64 位 Windows**；64 位系统里的**32 位程序**照样能用（安装包内含 x86 的 DLL + 引擎 + 服务）。
- 输入法本体（引擎 + 全部输入逻辑）跑在常驻服务 `xunyin-svc.exe` 里，宿主进程里的 TSF DLL 只做
  "送按键、把结果写回应用"，所以**改输入逻辑不用重开任何应用**。

## 功能

- **输入**：全拼 + 纠错表 + 可选模糊音（zh/z、ch/c、sh/s、n/l、f/h、r/l、前后鼻音，设置中心按需开启），另含**小鹤双拼 + 自然码辅助码**
  （`hc` → 好/号，`hc;nz` → 好、`hc;kk` → 号）；`rq`/`sj`/`xq`/`nl` → 日期/时间/星期/农历；`v` 模式
  （`v123` → 中文数字·大写·十六进制，`v1+2*3` → 直接算结果）；`zhangsan@`、`www.baidu` 补全邮箱/网址。
- **候选框**：跟随光标或固定位置、竖排/横排、字号/主题/自定义配色，点击·数字·空格选词。
- **状态栏**：中/英、中英标点、全/半角、符号面板、设置齿轮；可跨显示器拖动、按所在显示器 DPI 缩放、右键出菜单。
- **符号面板**：常用/数学/单位/序号/箭头/特殊/表情/颜文字，点一下直接上屏。
- **词库**：内置大词库 + 细胞词库可开关；**导入搜狗细胞词库（`.scel`）与文本词表**（低优先级，
  不抢普通候选）；自定义短语（最高优先级）；用户词典自学习；上游词库更新与回滚；用户词库备份/恢复。
- **删词**：组合中 `Ctrl+数字` 删掉错词（同时进黑名单，之后不再出现）。
- **联想与长句预测**：本地学习"上屏 A 后常跟着打 B"（联想），并用前两次上屏学习两词上下文的下一词
  （长句预测）；受控纠错处理重复按键与末尾 `gn`/`ng` 误序（如 `niiihao`→`nihao`、`shagn`→`shang`，
  两类错误可叠加），原始输入始终保留为第一候选来源。
- **热词、短语与屏蔽**：五个场景（通用/办公/开发/聊天/游戏）的热词与会话菜单；自定义短语最高优先级；
  用户屏蔽词（`Ctrl+数字` 删词后不再出现，可在数据目录 `blocked.txt` 维护）；快捷输入。
- **外观**：皮肤资源可改、可导出导入；状态栏与候选框按 DPI 缩放。
- **输入统计**：今日字数/次数/速度/时长，累计字数与使用天数。
- **隐私**：默认日志**不记用户输入**；密码框等敏感输入不接管按键、不弹候选窗；所有云端能力
  （云端热词）与加密同步**默认关闭**，云端只支持显式开启后的 HTTPS 拉取，不上传本地词库/统计；
  同步包用 AES-256-GCM + PBKDF2-HMAC-SHA256 端到端加密，口令不落盘，只同步设置/短语/热词/联想词。

## 安装

| 产物 | 说明 |
|---|---|
| `XunyinIME-Setup-<版本>-x64.exe` | 安装器：注册 x64 与 x86 两套 TSF、建快捷方式、写卸载项，装完打开设置中心 |
| `XunyinIME-<版本>-portable.zip` | 解压后以管理员运行 `register-ime.ps1` 注册输入法 |

切换输入法：语言栏选「中文（简体）→ 迅音输入法」，或 Win+Space。
卸载：安装版走「设置 → 应用」，或安装目录里的 `uninstall.exe`（支持 `--silent`、`--keep-user-data`）；
便携版用 `register-ime.ps1 -Unregister`。

安装位置：向导里选的是**父目录** —— 程序装进 `<所选>\XunyinIME`，数据（词库/配置/日志/皮肤）
放在并排的 `<所选>\Data`。默认父目录是 `%ProgramFiles%`，即 `%ProgramFiles%\XunyinIME`
与 `%ProgramFiles%\Data`；选了 `D:\Program Files` 就是这两层落在 D 盘。安装器会把实际数据
目录写进 `%LOCALAPPDATA%\com.xunyin.ime\datadir.conf`，主程序启动时读它（所以数据位置
与程序位置一致，不会"程序在 D 盘、数据跑回 C 盘"）。卸载默认保留数据目录，卸载向导里可勾选一并删除。

## 目录结构

```
xunyin-svc/          常驻服务：librime 引擎 + 全部输入逻辑（可随时重启）
xunyin-tsf/          TSF 文本服务 DLL：按键路由、组合串写回、候选窗、状态栏
xunyin-rime/         librime 封装（FFI / 会话 / 重载 / 方案清单），服务与设置中心共用
xunyin-ime/native/   设置中心（原生 Win32 自绘，无 WebView）
xunyin-ime/rime/     Rime 运行时数据（词库、方案、rime.dll）
tools/               部署、打包、资源生成脚本与调试工具
installer/           安装器（清单在 installer/app.toml）
```

## 构建

要求：Rust（MSVC 工具链）+ `rustup target add i686-pc-windows-msvc` + VS Build Tools（C++ 桌面负载）。
**不需要 Node** —— 设置中心是原生 Win32 程序。
Windows 产物统一静态链接 MSVC CRT（根目录 `.cargo/config.toml`），不依赖 VC++ 运行库；
安装包里打包前会逐个校验，动态 CRT 会直接让构建失败。

```powershell
.\tools\deploy-tsf.ps1 -Arch x64        # 编译 + 签名 + 注册 TSF（-Arch x86 是给 32 位程序用的那份）
.\tools\deploy-settings.ps1             # 设置中心（release）
.\tools\pack-installer.ps1              # 出安装包；版本号取自 xunyin-ime\native\Cargo.toml
.\tools\pack-installer.ps1 -SkipBuild -Sign -PfxPath <证书> -PfxPassword <口令>   # 签名版
```

部署脚本把产物放在固定的 `build\dev-deploy\`，注册表只指向那里（不指向 `target\`）：TSF 会把 DLL
加载进**每个正在输入的应用**，路径一变就会出现"注册表已是新 DLL、进程还持着旧的"的错位。
**改 DLL 代码仍需完全退出重开应用**；改词库/方案/配置/服务都不用。

## 什么能热更新，什么必须重开应用

| 改什么 | 怎么生效 |
|---|---|
| 词库、输入方案、候选来源、每页候选数 | 设置中心「重新部署」→ 后台重建索引后立刻生效 |
| 外观、按键行为、候选来源开关 | 保存即写重载请求 → 立刻生效 |
| 状态栏/候选框的皮肤资源 | 改文件 + 「重载配置」→ 立刻生效 |
| 设置中心开着时外部改了 `config.json`、皮肤、短语/热词/联想词文件或 `reload.request` | 约 1 秒内自动刷新界面与词表（有未保存的配置修改时只提示、不覆盖） |
| **输入逻辑**（重编 `xunyin-svc.exe`） | 服务自动换新 → **立刻生效，不用重开应用** |
| **DLL 里的代码**（TSF 交互、候选窗/状态栏绘制） | 必须完全退出重开应用（或注销重登） |

服务是怎么被换掉的：DLL 定时比对"服务 exe 的写入时刻 vs 运行中服务进程的启动时刻"，发现磁盘上的
exe 更新就杀掉旧服务、按新 exe 重启，宿主无感；协议只做最低版本校验（服务比 DLL 新可直接用）。
服务超时/断开时那颗键**交给本进程逻辑处理（绝不吞键）**，并暂停转发 3 秒后自动重试；
重连并预热成功后立即恢复转发，不等暂停期满。
服务无客户端 60 秒自动退出；同一条管道已有服务时新进程直接退出（单实例，避免两份引擎抢用户词库）。
命名管道只授权 SYSTEM / Administrators / 当前用户，并显式打低完整性标签——
即使服务先被提权应用拉起，同一用户下的普通权限应用也仍能连接（不会退回进程内旧逻辑）。

## 调试与测试

```powershell
.\tools\svc-probe.ps1 -Keys "N,I,H,A,O,SPACE" -Times 3       # 不依赖宿主应用直接驱动服务
.\tools\svc-probe.ps1 -Keys "N,I,SELECT:1,CMD:toggle_mode"  # 选词与命令
cargo test                                                  # 各 crate 的单元测试
cargo test --lib -- preedit:: keycode:: config:: quick_input:: stats::   # 跳过要完整部署的引擎用例
```

`xunyin-rime` 的 `rime_engine::tests` 首次运行要完整部署一次词库（数分钟，之后走缓存）。
`tools/tsf_test.html` 是浏览器里的候选跟随测试页；崩溃日志里的 RVA 用
`tools/disasm_rva.py <exe> 0x<RVA>` 反汇编。

## 数据与维护

数据目录 `%APPDATA%\com.xunyin.ime\`：`config.json`、`stats.json`、`custom_phrase.txt`（自定义短语）、
`import_dict.txt`（导入的词库）、`skins\`、`logs\`、`reload.request`（重载标记）。

- **从旧版本升级**：新版 `rime.dll` 与 `installation.yaml` 里记录的 `rime_version` 不一致时，
  首次启动会自动完整部署一次（重建索引；期间按键照常放行给应用），完成后即可正常输入。

- **日志**：默认不记用户输入（只记长度/数量）。排查输入问题：`New-Item "$env:APPDATA\com.xunyin.ime\log-input" -Force`
  （5 秒内生效），或设 `XUNYIN_LOG_INPUT=1`。日志在 `logs\tsf.log`（宿主 DLL）与 `logs\svc.log`（服务）。

- **索引重建（不依赖界面）**：`build\dev-deploy\tsf\xunyin-svc.exe --deploy` 跑完就退出，
  会重建索引并写 `reload.request`；失败时先打印进程身份和具体写不动的文件。
  看到 `身份 = 完整性=低（Low）` 就说明 exe 是从带 Low 标签的目录启动的（DSH 工作区即如此），
  低完整性进程写不了 `%APPDATA%`：`icacls <exe> /setintegritylevel Medium` 或把 exe 放到普通目录再跑；
  `tools\deploy-*.ps1` 部署后已自动归位。
- 设置中心「维护与备份」→ **备份与诊断**：导出诊断包、导出/导入全部设置、恢复内置皮肤；
  **维护**：打开数据/日志/皮肤目录、清空日志、恢复默认设置、重载配置、重新部署。
- 设置中心「词库管理 / 用户词库 / 导入与扩展」：上游词库更新（下载到暂存 → 部署 → 回滚）、
  用户词库备份/导出/恢复/清空、导入词库（txt/scel，含整个文件夹）、导出词库与细胞词库开关。
- 设置中心「自定义短语」：按编码或词条筛选、添加/更新/删除短语、导入/导出短语文件。
- 设置中心「输入 → 模糊音」：9 组相近读音开关（默认关闭，开启后自动重建索引；全拼与小鹤双拼分别适配各自键位规则）。
- 设置中心「云端热词」「加密同步」「隐私模式」：云端热词（默认关闭，仅 HTTPS、手动拉取）、端到端加密同步与本地隐私模式
  （AES-256-GCM + PBKDF2-HMAC-SHA256，口令不落盘，同步配置/短语/热词/联想词）。

## 自动构建

[.github/workflows/build.yml](.github/workflows/build.yml) **手动触发**（不挂 push）：编译 x64+x86 的
TSF/服务与设置中心 → 打包 x64 安装包与便携 zip → 发布 Release（标签 `v0.1.<构建序号>`，文件名一律英文）。
仓库 secrets 里配 `SIGN_PFX_BASE64` / `SIGN_PFX_PASSWORD` 即自动签名（不配则跳过，装时会有 SmartScreen 提示）。

## 待办

- **候选窗/状态栏/符号面板搬进服务进程**：改界面也不用重开应用；顺带解决"提权应用（管理员程序、
  部分游戏）里浮层画不出来"——那需要 `uiAccess` 清单。
- **游戏兼容**：装到 `System32\IME\<名字>\` + 代码签名（CS2 这类 Trusted Mode 只放行系统目录里的签名 DLL）。
- 多显示器 / 混合 DPI：按光标/窗口所在显示器取工作区与 DPI，支持跨屏拖动和分辨率/缩放变化重排；
  还需要在多屏真机（尤其混合缩放）上做回归验证。

## 第三方

- [Rime/librime](https://github.com/rime/librime) 1.19.0（LGPL）与内置 Rime 词库数据，见
  [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
- 安装器派生自 [huanfeng/wind-installer](https://github.com/huanfeng/wind-installer)，本地改动见
  [installer/PATCHES.md](installer/PATCHES.md)。
