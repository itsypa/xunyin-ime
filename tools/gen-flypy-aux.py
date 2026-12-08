#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""生成「小鹤双拼 + 自然码辅助码」的辅码表。

输入：
  - xunyin-ime/rime/data/rime_xunyin.dict.yaml 里 import_tables 列出的全部单字表
  - 自然码辅码词库（默认 build/tmp/aux-src/zrm_standard.dict.yaml，来自自然码 2000）
输出：
  - xunyin-ime/rime/data/cn_dicts/flypy_aux.dict.yaml

自然码词库的码是自然码双拼 + 『;』 + 两位辅助码，例如 `好\thk;nz`。
这里把自然码双拼反解成拼音，再转成小鹤双拼，得到 `好\thc;nz`。

源表不入库：默认从 build/tmp/aux-src/zrm_standard.dict.yaml 读取（可用 --zrm 指定），
生成产物 cn_dicts/flypy_aux.dict.yaml 随包提交；重新生成前需自行准备该自然码词库。
"""
from __future__ import annotations

import argparse
import collections
import os
import re
import sys


def parse_imports(dict_path: str) -> list[str]:
    imports: list[str] = []
    in_imports = False
    for line in open(dict_path, encoding="utf-8"):
        if line.strip() == "import_tables:":
            in_imports = True
            continue
        if in_imports:
            m = re.match(r"\s*-\s+(\S+)", line)
            if m:
                name = m.group(1)
                if not name.startswith("#"):
                    imports.append(name)
                continue
            if line.strip() and not line.startswith((" ", "\t")):
                break
    return imports


def parse_dict(path: str) -> list[tuple[str, str, float]]:
    rows: list[tuple[str, str, float]] = []
    started = False
    for line in open(path, encoding="utf-8"):
        if line.strip() == "...":
            started = True
            continue
        if not started:
            continue
        line = line.rstrip("\n")
        if not line or line.lstrip().startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) < 2:
            continue
        text, code = parts[0], parts[1]
        weight = 0.0
        if len(parts) >= 3:
            try:
                weight = float(parts[2].strip().rstrip("%"))
            except ValueError:
                weight = 0.0
        rows.append((text, code, weight))
    return rows


def flypy(pinyin: str) -> str:
    """小鹤双拼（与 xunyin_flypy.schema.yaml 的 algebra 保持一致）。"""
    s = pinyin
    # derive 的两条不影响主拼写，这里只生成标准小鹤码。
    s = re.sub(r"^([jqxy])u$", r"\1v", s)
    s = re.sub(r"^([aoe])([ioun])$", r"\1\1\2", s)
    s = re.sub(r"^([aoe])(ng)?$", r"\1\1\2", s)
    rules = [
        (r"iu$", "Q"),
        (r"(.)ei$", r"\1W"),
        (r"uan$", "R"),
        (r"[uv]e$", "T"),
        (r"un$", "Y"),
        (r"^sh", "U"),
        (r"^ch", "I"),
        (r"^zh", "V"),
        (r"uo$", "O"),
        (r"ie$", "P"),
        (r"(.)i?ong$", r"\1S"),
        (r"ing$|uai$", "K"),
        (r"(.)ai$", r"\1D"),
        (r"(.)en$", r"\1F"),
        (r"(.)eng$", r"\1G"),
        (r"[iu]ang$", "L"),
        (r"(.)ang$", r"\1H"),
        (r"ian$", "M"),
        (r"(.)an$", r"\1J"),
        (r"(.)ou$", r"\1Z"),
        (r"[iu]a$", "X"),
        (r"iao$", "N"),
        (r"(.)ao$", r"\1C"),
        (r"ui$", "V"),
        (r"(.)in$", r"\1B"),
    ]
    for pat, rep in rules:
        s = re.sub(pat, rep, s)
    return s.lower()


# 自然码双拼的 algebra（来自 rime 官方 double_pinyin.schema.yaml）。
# 这里用于把「自然码码」反查成拼音。
ZRM_RULES = [
    ("erase", r"^xx$", ""),
    ("derive", r"^([jqxy])u$", r"\1v"),
    ("derive", r"^([aoe])([ioun])$", r"\1\1\2"),
    ("xform", r"^([aoe])(ng)?$", r"\1\1\2"),
    ("xform", r"iu$", "Q"),
    ("xform", r"[iu]a$", "W"),
    ("xform", r"[uv]an$", "R"),
    ("xform", r"[uv]e$", "T"),
    ("xform", r"ing$|uai$", "Y"),
    ("xform", r"^sh", "U"),
    ("xform", r"^ch", "I"),
    ("xform", r"^zh", "V"),
    ("xform", r"uo$", "O"),
    ("xform", r"[uv]n$", "P"),
    ("xform", r"i?ong$", "S"),
    ("xform", r"[iu]ang$", "D"),
    ("xform", r"(.)en$", r"\1F"),
    ("xform", r"(.)eng$", r"\1G"),
    ("xform", r"(.)ang$", r"\1H"),
    ("xform", r"ian$", "M"),
    ("xform", r"(.)an$", r"\1J"),
    ("xform", r"iao$", "C"),
    ("xform", r"(.)ao$", r"\1K"),
    ("xform", r"(.)ai$", r"\1L"),
    ("xform", r"(.)ei$", r"\1Z"),
    ("xform", r"ie$", "X"),
    ("xform", r"ui$", "V"),
    ("xform", r"(.)ou$", r"\1B"),
    ("xform", r"in$", "N"),
]


def apply_rule(kind: str, pattern: str, repl: str, s: str) -> list[str]:
    if kind == "erase":
        return [] if re.search(pattern, s) else [s]
    if kind == "derive":
        out = [s]
        if re.search(pattern, s):
            out.append(re.sub(pattern, repl, s))
        return out
    if kind == "xform":
        return [re.sub(pattern, repl, s)]
    raise ValueError(kind)


def zrm_codes(pinyin: str) -> list[str]:
    states = [pinyin]
    for kind, pattern, repl in ZRM_RULES:
        nxt: list[str] = []
        for s in states:
            nxt.extend(apply_rule(kind, pattern, repl, s))
        states = nxt
    # xlit 大写转小写
    return sorted({s.lower() for s in states})


def decode_zrm(main: str, inverse: dict[str, list[str]]) -> list[str]:
    return inverse.get(main, [])


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--data-dir",
        default=os.path.join("xunyin-ime", "rime", "data"),
        help="Rime 共享数据目录",
    )
    ap.add_argument(
        "--zrm",
        default=os.path.join("build", "tmp", "aux-src", "zrm_standard.dict.yaml"),
        help="自然码辅码词库",
    )
    ap.add_argument("--out", default=None)
    args = ap.parse_args()

    data_dir = args.data_dir
    out_path = args.out or os.path.join(data_dir, "cn_dicts", "flypy_aux.dict.yaml")
    root_dict = os.path.join(data_dir, "rime_xunyin.dict.yaml")
    imports = parse_imports(root_dict)
    if not imports:
        print("未能从 rime_xunyin.dict.yaml 读到 import_tables", file=sys.stderr)
        return 1

    readings: dict[str, dict[str, float]] = collections.defaultdict(dict)
    for name in imports:
        path = os.path.join(data_dir, name + ".dict.yaml")
        if not os.path.exists(path):
            print(f"跳过不存在的词库: {path}", file=sys.stderr)
            continue
        for text, code, weight in parse_dict(path):
            if len(text) != 1 or " " in code or "\t" in code:
                continue
            readings[text][code] = max(readings[text].get(code, 0.0), weight)

    all_pinyin = sorted({p for m in readings.values() for p in m})
    inverse: dict[str, list[str]] = collections.defaultdict(list)
    for p in all_pinyin:
        for code in zrm_codes(p):
            inverse[code].append(p)
    for code in inverse:
        inverse[code] = sorted(set(inverse[code]))

    zrm_rows = parse_dict(args.zrm)
    # char -> {pinyin: (aux, weight)}，只保留能反解到该字读音的条目
    valid: dict[str, dict[str, tuple[str, float]]] = collections.defaultdict(dict)
    # char -> (aux, weight)，反解失败时的兜底（取权重最高的自然码条目）
    fallback: dict[str, tuple[str, float]] = {}
    skipped = 0
    for text, code, weight in zrm_rows:
        if len(text) != 1 or ";" not in code:
            continue
        main_code, aux = code.split(";", 1)
        if not re.fullmatch(r"[a-z]{1,3}", main_code) or not re.fullmatch(r"[a-z]{2}", aux):
            continue
        pinyins = decode_zrm(main_code, inverse)
        matched = [p for p in pinyins if p in readings.get(text, {})]
        if matched:
            for p in matched:
                old = valid[text].get(p)
                if old is None or weight > old[1]:
                    valid[text][p] = (aux, weight)
        else:
            skipped += 1
        if text not in fallback or weight > fallback[text][1]:
            fallback[text] = (aux, weight)

    entries: dict[tuple[str, str], float] = {}
    no_reading = 0
    for text, aux_weight in fallback.items():
        by_pinyin = readings.get(text)
        if not by_pinyin:
            no_reading += 1
            continue
        chosen = valid.get(text, {})
        # 该字所有读音里最可靠的辅码，作为未单独覆盖读音的兜底
        primary_aux = (
            max(chosen.values(), key=lambda v: v[1])[0]
            if chosen
            else aux_weight[0]
        )
        for p, base_weight in by_pinyin.items():
            aux = chosen.get(p, (primary_aux, 0.0))[0]
            code = f"{flypy(p)};{aux}"
            w = base_weight if base_weight > 0 else aux_weight[1]
            key = (text, code)
            if w > entries.get(key, -1.0):
                entries[key] = w

    lines = [
        "# Rime dictionary",
        "# encoding: utf-8",
        "#",
        "# 小鹤双拼 + 自然码辅助码（单字）。",
        "# 由 tools/gen-flypy-aux.py 从自然码 2000 辅码表生成，请勿手工编辑。",
        "---",
        "name: flypy_aux",
        "version: \"2026.12.07\"",
        "sort: by_weight",
        "use_preset_vocabulary: false",
        "...",
        "",
    ]
    for (text, code), weight in sorted(
        entries.items(), key=lambda kv: (kv[0][1], -kv[1], kv[0][0])
    ):
        if weight > 0:
            lines.append(f"{text}\t{code}\t{weight:g}")
        else:
            lines.append(f"{text}\t{code}")
    lines.append("")

    os.makedirs(os.path.dirname(out_path), exist_ok=True)
    with open(out_path, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines))

    print(f"单字表: {len(readings)} 个字，{len(all_pinyin)} 个拼音音节")
    print(f"自然码条目: {len(zrm_rows)}，反解失败 {skipped} 条")
    print(f"生成辅码条目: {len(entries)} 条 -> {out_path}")
    print(f"无读音可配: {no_reading} 个字")
    for ch in "好号毫浩中双国你人雪":
        for (t, c), w in entries.items():
            if t == ch:
                print(f"  {t}\t{c}\t{w:g}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
