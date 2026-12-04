#!/usr/bin/env python3
"""金样本校验器 + 冻结器（规范 §6）。

    python3 golden-samples/validate.py            # 校验（默认；SHA256SUMS 必须存在且一致）
    python3 golden-samples/validate.py --seal     # 冻结：重写 SHA256SUMS
    python3 golden-samples/validate.py --list     # 只打印清单

**fail-closed**：SHA256SUMS 缺失 / 少一行 / 多一行，一律判红。理由和 `verify.sh`
第 0 步门禁自检同源——校验器「找不到东西」时若报绿，整个门禁就变成装饰品。

分三层检查：

1. **结构**：`schema` 常量、必填字段、类型、优先级取值、id 与文件名一致；
2. **语义**：夹具集合与规范 §4 清单逐条对齐（丢一条、多一条都红）；
3. **哈希**：文件内容与 `SHA256SUMS` 逐字节一致。

校验器不执行夹具，只做契约检查。执行在 `crates/term-screen/tests/golden_samples.rs`。
"""

import hashlib
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
CASES = os.path.join(HERE, "cases")
SUMS = os.path.join(HERE, "SHA256SUMS")
SCHEMA = "windterm-golden/1"

# 规范 §4 的清单，顺序即文档顺序。少一条或多一条都要红：清单是契约的一部分。
EXPECTED_IDS = [
    "ascii-basic-print",
    "long-line-wrap-80",
    "long-line-wrap-40",
    "reflow-grow-40-to-120",
    "reflow-shrink-120-to-40",
    "wide-char-boundary",
    "copy-wrapline-no-break",
    "scrollback-trim",
    "osc133-command-blocks",
    "alt-screen-swap",
    "cursor-shape-visibility",
    "bracketed-paste-mode",
    "sgr-colors-256",
    "query-da-decrqm",
    "osc133-preparse",
    "child-exit-drain",
]

ACTION_TYPES = {"feed", "resize", "scroll", "select", "check"}
CELL_FLAGS = {"WRAPLINE", "WIDE_CHAR", "WIDE_CHAR_SPACER"}
ASSERTION_OPS = {
    "cell_flag",
    "no_split_wide_char",
    "mode_set",
    "mode_unset",
    "pty_write_count_at_least",
    "abs_row_align",
    "cell_fg",
    "cell_bg",
}
ROW_ROLES = {"plain", "continuation", "prompt"}
CURSOR_SHAPES = {"block", "underline", "beam", "hollow_block", "hidden"}
EXPECT_SCALARS = {
    "alt",
    "display_offset",
    "cursor_visible",
    "cursor_shape",
    "history",
    "base_row",
    "content_chars",
    "command_block_count",
    "clipboard",
}
EXPECT_STRUCTS = {"visible_lines", "pty_writes", "modes", "row_roles", "assertions", "cursor"}

errors = []


def bad(case_id, msg):
    errors.append("%s: %s" % (case_id, msg))


def need(case_id, obj, key, kind, where="case"):
    if key not in obj:
        bad(case_id, "%s 缺必填字段 %s" % (where, key))
        return False
    if not isinstance(obj[key], kind):
        bad(case_id, "%s.%s 类型应为 %s" % (where, key, getattr(kind, "__name__", kind)))
        return False
    return True


def check_expect(case_id, exp, where):
    if not isinstance(exp, dict):
        bad(case_id, "%s 必须是对象" % where)
        return
    unknown = set(exp) - EXPECT_SCALARS - EXPECT_STRUCTS - {"pending_upstream_capture"}
    if unknown:
        bad(case_id, "%s 出现未知字段 %s（新增字段必须先改规范，别让拼写错误静默失效）"
            % (where, sorted(unknown)))

    if "alt" in exp and not isinstance(exp["alt"], bool):
        bad(case_id, "%s.alt 必须是布尔" % where)
    for k in ("display_offset", "history", "base_row", "content_chars", "command_block_count"):
        if k in exp and not isinstance(exp[k], int):
            bad(case_id, "%s.%s 必须是整数" % (where, k))
    if "cursor_visible" in exp and not isinstance(exp["cursor_visible"], bool):
        bad(case_id, "%s.cursor_visible 必须是布尔" % where)
    if "cursor_shape" in exp and exp["cursor_shape"] not in CURSOR_SHAPES:
        bad(case_id, "%s.cursor_shape 取值非法：%r" % (where, exp["cursor_shape"]))
    if "cursor_shape" in exp and where != "expect":
        pass  # check 里也允许，规则同上

    if "cursor" in exp:
        cur = exp["cursor"]
        if not isinstance(cur, dict) or set(cur) != {"line", "col"}:
            bad(case_id, "%s.cursor 必须是 {line, col}" % where)
        else:
            for k in ("line", "col"):
                if not isinstance(cur[k], int) or cur[k] < 0:
                    bad(case_id, "%s.cursor.%s 必须是非负整数" % (where, k))

    if "visible_lines" in exp:
        rows = exp["visible_lines"]
        if not isinstance(rows, list) or not rows:
            bad(case_id, "%s.visible_lines 必须是非空数组" % where)
        else:
            seen = set()
            for r in rows:
                if not isinstance(r, dict):
                    bad(case_id, "%s.visible_lines 元素必须是对象" % where)
                    continue
                if set(r) - {"row", "text", "wrap"}:
                    bad(case_id, "%s.visible_lines 出现未知键 %s" % (where, sorted(set(r))))
                if not isinstance(r.get("row"), int) or r["row"] < 0:
                    bad(case_id, "%s.visible_lines[].row 必须是非负整数" % where)
                if not isinstance(r.get("text"), str):
                    bad(case_id, "%s.visible_lines[].text 必须是字符串" % where)
                if "wrap" in r and not isinstance(r["wrap"], bool):
                    bad(case_id, "%s.visible_lines[].wrap 必须是布尔" % where)
                if r.get("row") in seen:
                    bad(case_id, "%s.visible_lines 行 %r 重复" % (where, r.get("row")))
                seen.add(r.get("row"))

    if "modes" in exp:
        if not isinstance(exp["modes"], list) or not all(isinstance(m, str) for m in exp["modes"]):
            bad(case_id, "%s.modes 必须是字符串数组" % where)

    if "pty_writes" in exp:
        if not isinstance(exp["pty_writes"], list) or not all(
            isinstance(s, str) for s in exp["pty_writes"]
        ):
            bad(case_id, "%s.pty_writes 必须是字符串数组" % where)

    if "row_roles" in exp:
        arr = exp["row_roles"]
        if not isinstance(arr, list):
            bad(case_id, "%s.row_roles 必须是数组" % where)
        else:
            for r in arr:
                if not isinstance(r, dict) or set(r) != {"line", "role"}:
                    bad(case_id, "%s.row_roles 元素必须是 {line, role}" % where)
                elif r["role"] not in ROW_ROLES:
                    bad(case_id, "%s.row_roles 角色非法：%r" % (where, r["role"]))

    if "assertions" in exp:
        arr = exp["assertions"]
        if not isinstance(arr, list):
            bad(case_id, "%s.assertions 必须是数组" % where)
            return
        for a in arr:
            if not isinstance(a, dict) or "op" not in a:
                bad(case_id, "%s.assertions 元素必须带 op" % where)
                continue
            if a["op"] not in ASSERTION_OPS:
                bad(case_id, "%s.assertions 出现未知算子 %r" % (where, a["op"]))
                continue
            if a["op"] == "cell_flag":
                if not isinstance(a.get("col"), int) or not isinstance(a.get("line"), int):
                    bad(case_id, "%s cell_flag 需要 line/col" % where)
                if a.get("flag") not in CELL_FLAGS:
                    bad(case_id, "%s cell_flag 的 flag 非法：%r" % (where, a.get("flag")))
            if a["op"] in ("mode_set", "mode_unset") and not isinstance(a.get("mode"), str):
                bad(case_id, "%s %s 需要 mode" % (where, a["op"]))
            if a["op"] == "pty_write_count_at_least" and not isinstance(a.get("n"), int):
                bad(case_id, "%s pty_write_count_at_least 需要 n" % where)
            if a["op"] in ("cell_fg", "cell_bg"):
                v = a.get("value")
                ok = isinstance(v, str) and (
                    v == "default"
                    or (v.startswith("indexed:") and v[8:].isdigit())
                    or (v.startswith("rgb:") and len(v[4:].split(",")) == 3)
                )
                if not ok:
                    bad(case_id, "%s %s 的 value 非法：%r" % (where, a["op"], v))


def check_case(path, data):
    case_id = os.path.splitext(os.path.basename(path))[0]
    if not isinstance(data, dict):
        bad(case_id, "顶层必须是对象")
        return
    need(case_id, data, "schema", str)
    if data.get("schema") != SCHEMA:
        bad(case_id, "schema 必须是 %r，实际 %r" % (SCHEMA, data.get("schema")))
    need(case_id, data, "id", str)
    if data.get("id") != case_id:
        bad(case_id, "id 与文件名不一致（id=%r）" % data.get("id"))
    need(case_id, data, "title", str)
    need(case_id, data, "priority", str)
    if data.get("priority") not in ("P0", "P1"):
        bad(case_id, "priority 必须是 P0/P1")
    need(case_id, data, "rationale", str)
    r = data.get("rationale") or ""
    if len(r) < 30:
        bad(case_id, "rationale 太短（%d 字）：规范 §7.3 要求能对应到具体痛点或评审编号" % len(r))
    if "TODO" in r.upper():
        bad(case_id, "rationale 里留着 TODO")

    if need(case_id, data, "setup", dict):
        s = data["setup"]
        for k in ("term", "cols", "rows", "history_size"):
            if k not in s:
                bad(case_id, "setup 缺 %s" % k)
        for k in ("cols", "rows", "history_size"):
            if isinstance(s.get(k), int) and s[k] <= 0:
                bad(case_id, "setup.%s 必须为正" % k)
        if not isinstance(s.get("term"), str):
            bad(case_id, "setup.term 必须是字符串")

    if "actions" not in data or not isinstance(data["actions"], list) or not data["actions"]:
        bad(case_id, "actions 必须是非空数组")
    else:
        for a in data["actions"]:
            if not isinstance(a, dict) or a.get("type") not in ACTION_TYPES:
                bad(case_id, "actions 出现未知类型：%r" % (a if not isinstance(a, dict) else a.get("type")))
                continue
            t = a["type"]
            if t == "feed":
                if not isinstance(a.get("bytes"), str):
                    bad(case_id, "feed 需要 bytes 字符串")
                if "repeat" in a and not isinstance(a["repeat"], int):
                    bad(case_id, "feed.repeat 必须是整数")
            if t == "resize" and not (isinstance(a.get("cols"), int) and isinstance(a.get("rows"), int)):
                bad(case_id, "resize 需要 cols/rows")
            if t == "scroll":
                if set(a) - {"type", "delta"} or not isinstance(a.get("delta"), int):
                    bad(case_id, "scroll 只接受整数 delta")
            if t == "select" and a.get("all") is not True:
                bad(case_id, "select 目前只支持 all=true")
            if t == "check":
                check_expect(case_id, a.get("expect"), "check.expect")

    if "expect" not in data or not isinstance(data["expect"], dict) or not data["expect"]:
        bad(case_id, "expect 必须是非空对象")
    else:
        check_expect(case_id, data["expect"], "expect")
        puc = data["expect"].get("pending_upstream_capture", [])
        if puc and (not isinstance(puc, list) or not all(isinstance(x, str) for x in puc)):
            bad(case_id, "pending_upstream_capture 必须是字符串数组")

    # 规范 §7.4：查询应答里带版本串 / 依赖宿主像素的那几条不许伪造。
    if case_id == "query-da-decrqm":
        puc = (data.get("expect") or {}).get("pending_upstream_capture") or []
        if not puc:
            bad(case_id, "必须登记 pending_upstream_capture（DA2 版本串 / CSI 14t 像素不许编造）")


def sha256_of(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def collect():
    if not os.path.isdir(CASES):
        print("✗ 目录不存在：%s" % CASES)
        return None
    files = sorted(f for f in os.listdir(CASES) if f.endswith(".json"))
    out = []
    for f in files:
        path = os.path.join(CASES, f)
        with open(path, encoding="utf-8") as fh:
            data = json.load(fh)
        out.append((f, path, data))
    return out


def main(argv):
    seal = "--seal" in argv
    cases = collect()
    if cases is None:
        return 1
    if not cases:
        print("✗ cases/ 为空 —— 校验器会「什么都没查到」却看起来通过，因此直接判红")
        return 1

    # 2. 语义层：与规范清单逐条对齐
    got = [os.path.splitext(f)[0] for f, _, _ in cases]
    for cid in EXPECTED_IDS:
        if cid not in got:
            errors.append("%s: 清单里有、cases/ 里没有" % cid)
    for cid in got:
        if cid not in EXPECTED_IDS:
            errors.append("%s: cases/ 里有、规范清单没有（要么补进规范，要么删掉）" % cid)

    ids = set()
    for f, path, data in cases:
        check_case(path, data)
        cid = os.path.splitext(f)[0]
        if cid in ids:
            errors.append("%s: 重复 id" % cid)
        ids.add(cid)

    lines = []
    for f, path, _ in cases:
        lines.append("%s  cases/%s" % (sha256_of(path), f))
    lines.sort()

    # 3. 哈希层
    if seal:
        with open(SUMS, "w", encoding="utf-8") as fh:
            fh.write("\n".join(lines) + "\n")
        print("✓ 已冻结 %d 份夹具 → %s" % (len(lines), SUMS))
    else:
        if not os.path.exists(SUMS):
            errors.append("SHA256SUMS 缺失：未冻结的夹具等于没有契约（跑 --seal 后再提交）")
        else:
            recorded = open(SUMS, encoding="utf-8").read().strip().splitlines()
            recorded = [l for l in recorded if l.strip()]
            if recorded != lines:
                for l in recorded:
                    if l not in lines:
                        errors.append("SHA256SUMS 里的行与当前文件不符：%s" % l.split("  ")[-1])
                for l in lines:
                    if l not in recorded:
                        errors.append("文件未登记进 SHA256SUMS：%s" % l.split("  ")[-1])

    if errors:
        for e in errors:
            print("✗ %s" % e)
        print("\n共 %d 项失败" % len(errors))
        return 1

    p0 = sum(1 for _, _, d in cases if d.get("priority") == "P0")
    print("✓ %d 份夹具结构合法（P0 %d / P1 %d），与规范清单一致，哈希一致"
          % (len(cases), p0, len(cases) - p0))
    if "--list" in argv or seal:
        for cid in EXPECTED_IDS:
            print("  %s" % cid)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
