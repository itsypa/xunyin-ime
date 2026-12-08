# 第三方组件声明

本项目使用以下第三方组件/数据：

## Rime / librime

- 项目：[Rime/librime](https://github.com/rime/librime)
- 版本：**1.18.0**（2026-11-25 发布；取自上游 Release 的 Windows-msvc x64/x86 预编译包）
- 升级：`tools/update-librime.ps1 -Version <x.y.z>`（只换二进制与头文件，不动词库数据）
- 许可：LGPL-3.0（运行时以独立 DLL 形式分发）
- 说明：`xunyin-ime/rime/rime.dll`（x64）与 `xunyin-ime/rime-x86/rime.dll`（x86）
  为 librime 构建产物，安装后分别位于 `tsf\` 与 `tsf-x86\`（与同架构的 TSF DLL 同目录）。
  升级时同步替换同目录的 `rime.lib`、`rime_api*.h`、`rime_levers_api.h` 与
  `rime_dict_manager.exe`。

## Rime 词库数据

- 来源：Rime 官方与社区词库（cn_dicts、cn_dicts_cell、en_dicts、luna_pinyin
  词表、opencc 等），位于 `xunyin-ime/rime/data`。中文词库取自
  [gaboolic/rime-frost](https://github.com/gaboolic/rime-frost) 的发布包，其中多数
  词表又源自 [iDvel/rime-ice](https://github.com/iDvel/rime-ice) 等上游。
- 许可：各上游仓库的许可（GPL/LGPL 与开放词库许可），具体以各文件头注明的
  版权与来源为准。
- 范围：本输入法只做拼音，随包两个方案：`xunyin_rich`（全拼）与
  `xunyin_flypy`（小鹤双拼 + 自然码辅助码）。小鹤键位沿用 Rime 官方
  `double_pinyin_flypy` 的键位表；辅助码取自社区整理的自然码 2000 单字辅码表
  （`zrm_pinyin.standard_unique`），由 `tools/gen-flypy-aux.py` 生成
  `cn_dicts/flypy_aux.dict.yaml`，只保留单字辅助码，不引入自然码的主码或方案。
  该辅码表的来源与许可以其上游词表为准。五笔/仓颉/笔画等无关方案与词表
  （stroke、cangjie5、luna_pinyin 方案定义）已从随包数据中移除；Rime 自带的
  `double_pinyin*` 方案定义也不随包。`luna_pinyin.dict.yaml` 仅作为词表被引用。

## 词库取材规则（重要）

升级上游词库时**只取中文词库**：`cn_dicts/`、`cn_dicts_cell/`。
英文词库（`en_dicts/`）、简繁与符号表（`opencc/`）、语句模型（`essay.txt`）、
标点表（`symbols.yaml`）一律**保留我们自己的版本**——它们会直接改变输入行为
（例如 symbols.yaml 的 full_shape `'/' : [ ／, ÷ ]` 会让斜杠变成"选词"，
而不是直接上屏顿号）。

## 界面参考

- 状态栏视觉风格参考搜狗输入法默认状态栏（仅借鉴外观，无代码/素材复用）。

## wind-installer（安装器）

- 项目：[huanfeng/wind-installer](https://github.com/huanfeng/wind-installer)
- 许可：MIT
- 说明：`installer/` 目录为其源码副本（清单驱动的 Windows 安装器生成器）。
  本项目用它生成 `XunyinIME-Setup-<版本>.exe`（含卸载器），清单见
  `installer/app.toml`。原项目的 LICENSE 与 NOTICE 保留在 `installer/` 内。

## windui

- 项目：[huanfeng/wind-ui-rust](https://github.com/huanfeng/wind-ui-rust)
- 许可：MIT
- 说明：`installer/` 的安装/卸载向导 GUI 依赖（经 crates.io 引入，未随仓库分发源码）。
