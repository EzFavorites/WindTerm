#!/usr/bin/env python3
"""一次性生成器：写出 `cases/*.json`（16 份金样本夹具）。

**禁止在冻结后重跑**（规范 §6.3）。冻结协议在 `../terminal-refactor-04-golden-samples.md`。

# 为什么这个脚本里没有一行 VT 代码

规范 §2 的硬约束：期望值必须由**规范推导**（ANSI / xterm 语义 + 上游 API 事实）
人工定义，不许「跑一遍当前内核、把输出存成期望」。

因此本脚本只做两件事：拼字节串、按 ASCII 宽度算折行。所有数字都是算出来的，
不是测出来的。凡是算不出来的（DA2 的版本串、依赖宿主像素的 `CSI 14t`），
就登记进 `pending_upstream_capture`——宁可留白，也不伪造。

# 怎么核对

`visible_lines` 的文本按「行末去尾空格」比较，`cursor.line` / `cursor.col` 都是
**0 基**（`line` 是可见区行号，`col` 是下一字符的列）。带 `wrap: true` 的行表示
该行末 cell 带 `WRAPLINE`——它和下一行是同一条逻辑行。

用法：
    python3 golden-samples/bootstrap.py            # 写 cases/
    python3 golden-samples/validate.py --seal      # 冻结（写 SHA256SUMS）
"""

import json
import os

HERE = os.path.dirname(os.path.abspath(__file__))
CASES = os.path.join(HERE, "cases")

ESC = "\x1b"
BEL = "\x07"
ST = ESC + "\\"

SCHEMA = "windterm-golden/1"


# ── 小工具 ────────────────────────────────────────────────────────────────


def feed(text, repeat=None):
    a = {"type": "feed", "bytes": text}
    if repeat is not None:
        a["repeat"] = repeat
    return a


def feed_chunked(text, chunk):
    """按固定长度切块喂——PTY 一次 read 不保证完整序列，夹具要反映这一点。"""
    return [{"type": "feed", "bytes": text[i : i + chunk]} for i in range(0, len(text), chunk)]


def resize(cols, rows):
    return {"type": "resize", "cols": cols, "rows": rows}


def scroll(delta):
    """`delta` 正数 = 往历史看（`display_offset` 增加）。"""
    return {"type": "scroll", "delta": delta}


def select_all():
    return {"type": "select", "all": True}


def check(expect):
    """中间态断言：夹具的 expect 只描述终态，序列类骨架靠它钉住中间那一步。"""
    return {"type": "check", "expect": expect}


def line(row, text, wrap=False):
    return {"row": row, "text": text, "wrap": wrap}


def case(**kw):
    kw.setdefault("schema", SCHEMA)
    kw.setdefault("expect", {})
    return kw


# ── 逐条夹具 ──────────────────────────────────────────────────────────────

CASES_LIST = []


def add(c):
    CASES_LIST.append(c)


# 1. ascii-basic-print ─────────────────────────────────────────────────────
add(
    case(
        id="ascii-basic-print",
        title="基础输出与光标推进",
        priority="P0",
        rationale=(
            "最小可信基线：三行文本、两次 CRLF 之后光标必须停在第四行行首左一格。"
            "任何内核迁移若连这条都不对，后面 15 条都没有判别力。"
        ),
        setup={"term": "xterm-256color", "cols": 80, "rows": 24, "history_size": 1000},
        actions=[feed("abc"), feed("\r\n"), feed("def"), feed("\r\n"), feed("xyz")],
        expect={
            "visible_lines": [line(0, "abc"), line(1, "def"), line(2, "xyz")],
            "cursor": {"line": 2, "col": 3},
            "cursor_visible": True,
            "display_offset": 0,
            "modes": ["SHOW_CURSOR", "LINE_WRAP"],
            "alt": False,
            "assertions": [{"op": "abs_row_align"}],
        },
    )
)

# 2. long-line-wrap-80 ────────────────────────────────────────────────────
# 305 字符 = "echo " (5) + 300 个 'a'。80 列下：80 / 80 / 80 / 65。
_LONG = "echo " + "a" * 300
add(
    case(
        id="long-line-wrap-80",
        title="长行软折行（80 列）",
        priority="P0",
        rationale=(
            "用户实测指令 `echo aaaa…`（300 个 a）。这是「区域重叠、缩放乱码」被第一次"
            "看见的那条输入，也是 WRAPLINE 链与复制无断点的验证起点。"
        ),
        setup={"term": "xterm-256color", "cols": 80, "rows": 24, "history_size": 1000},
        actions=[feed("echo "), feed("a", repeat=300)],
        expect={
            "visible_lines": [
                line(0, _LONG[0:80], wrap=True),
                line(1, _LONG[80:160], wrap=True),
                line(2, _LONG[160:240], wrap=True),
                line(3, _LONG[240:305]),
            ],
            "cursor": {"line": 3, "col": 65},
            "display_offset": 0,
            "modes": ["LINE_WRAP", "SHOW_CURSOR"],
            "assertions": [
                {"op": "cell_flag", "line": 0, "col": 79, "flag": "WRAPLINE"},
                {"op": "cell_flag", "line": 2, "col": 79, "flag": "WRAPLINE"},
                {"op": "cell_flag", "line": 3, "col": 64, "flag": "WRAPLINE", "absent": True},
                {"op": "abs_row_align"},
            ],
        },
    )
)

# 3. long-line-wrap-40 ────────────────────────────────────────────────────
# 同一输入，40 列：7 行满 40 + 第 8 行 25。
add(
    case(
        id="long-line-wrap-40",
        title="长行软折行（40 列）",
        priority="P0",
        rationale=(
            "同一字节流在窄网格下的折行点必须与 80 列那条自洽——两条并排比对，"
            "才能把「折行位置算错」与「折行位置对但行号漂了」区分开。"
        ),
        setup={"term": "xterm-256color", "cols": 40, "rows": 24, "history_size": 1000},
        actions=[feed("echo "), feed("a", repeat=300)],
        expect={
            "visible_lines": [line(i, _LONG[i * 40 : (i + 1) * 40], wrap=(i < 7)) for i in range(8)],
            "cursor": {"line": 7, "col": 25},
            "display_offset": 0,
            "assertions": [
                {"op": "cell_flag", "line": 6, "col": 39, "flag": "WRAPLINE"},
                {"op": "cell_flag", "line": 7, "col": 24, "flag": "WRAPLINE", "absent": True},
                {"op": "abs_row_align"},
            ],
        },
    )
)

# 4. reflow-grow-40-to-120 ────────────────────────────────────────────────
add(
    case(
        id="reflow-grow-40-to-120",
        title="扩宽后续行拉回（40 → 120 列）",
        priority="P0",
        rationale=(
            "评审错误 1：扩宽时被拆开的长行必须重新拼回，物理行数从 8 降到 3。"
            "拼不回来就是用户说的「缩放之后内容碎成一地」。"
        ),
        setup={"term": "xterm-256color", "cols": 40, "rows": 24, "history_size": 1000},
        actions=[feed("echo "), feed("a", repeat=300), resize(120, 24)],
        expect={
            "visible_lines": [
                line(0, _LONG[0:120], wrap=True),
                line(1, _LONG[120:240], wrap=True),
                line(2, _LONG[240:305]),
            ],
            "cursor": {"line": 2, "col": 65},
            "display_offset": 0,
            "assertions": [
                {"op": "no_split_wide_char"},
                {"op": "cell_flag", "line": 1, "col": 119, "flag": "WRAPLINE"},
                {"op": "cell_flag", "line": 2, "col": 64, "flag": "WRAPLINE", "absent": True},
                {"op": "abs_row_align"},
            ],
        },
    )
)

# 5. reflow-shrink-120-to-40 ──────────────────────────────────────────────
add(
    case(
        id="reflow-shrink-120-to-40",
        title="缩窄后长行拆分（120 → 40 列）",
        priority="P0",
        rationale=(
            "与 4 号互为逆运算：缩窄必须重新拆分且**字符一个不少**（305 个字符，"
            "其中一个空格，拆完非空格数仍是 304）。"
            "锚定方式在这里是**产品决策**：内核把光标所在行钉在原行号上，"
            "上面放不下的行上溢进 scrollback（`display_offset` 仍为 0，眼睛停在光标上）。"
            "反过来顶对齐会让光标随内容往下跳——打字时整屏闪烁，已否决。"
        ),
        setup={"term": "xterm-256color", "cols": 120, "rows": 24, "history_size": 1000},
        actions=[feed("echo "), feed("a", repeat=300), resize(40, 24)],
        expect={
            # 原 3 行（120 列）拆成 8 行（40 列）；光标所在行布局不变，
            # 上面放不下的 5 行进 scrollback，可见区只剩末尾 3 行。
            "visible_lines": [
                line(0, _LONG[200:240], wrap=True),
                line(1, _LONG[240:280], wrap=True),
                line(2, _LONG[280:305]),
                line(3, ""),
            ],
            "cursor": {"line": 2, "col": 25},
            "display_offset": 0,
            "history": 5,
            "content_chars": 304,
            "assertions": [
                {"op": "no_split_wide_char"},
                {"op": "abs_row_align"},
            ],
        },
    )
)

# 6. wide-char-boundary ───────────────────────────────────────────────────
add(
    case(
        id="wide-char-boundary",
        title="宽字符落在行末（78 个 x + 中）",
        priority="P0",
        rationale=(
            "评审错误 1 / A1：宽字符占两格，写在第 78、79 列时必须主体+spacer 相邻。"
            "主体留在行末、spacer 掉到下一行，就是屏幕上那半个字。"
        ),
        setup={"term": "xterm-256color", "cols": 80, "rows": 24, "history_size": 1000},
        actions=[feed("x" * 78 + "\u4e2d"), feed("\r\n"), feed("ab\u4e2d\u4e2dcd")],
        expect={
            "visible_lines": [line(0, "x" * 78 + "\u4e2d"), line(1, "ab\u4e2d\u4e2dcd")],
            "cursor": {"line": 1, "col": 8},
            "assertions": [
                {"op": "cell_flag", "line": 0, "col": 78, "flag": "WIDE_CHAR"},
                {"op": "no_split_wide_char"},
                {"op": "abs_row_align"},
            ],
        },
    )
)

# 7. copy-wrapline-no-break ───────────────────────────────────────────────
add(
    case(
        id="copy-wrapline-no-break",
        title="复制软折行不插换行",
        priority="P0",
        rationale=(
            "用户提的第一条复制约束：「首先要保证复制没有多余断点」。"
            "软折行末 cell 带 WRAPLINE，复制时因此不插 `\\n`；插了就是把一条命令"
            "粘成四条，粘回终端直接执行出错。"
        ),
        setup={"term": "xterm-256color", "cols": 80, "rows": 24, "history_size": 1000},
        actions=[feed("echo "), feed("a", repeat=300), select_all()],
        expect={
            # 无尾随换行：复制结果按 `trim_end` 后比较（见 runner 注释）。
            "clipboard": _LONG,
            "content_chars": 304,
            "assertions": [{"op": "cell_flag", "line": 0, "col": 79, "flag": "WRAPLINE"}],
        },
    )
)

# 8. scrollback-trim ──────────────────────────────────────────────────────
# 20 列 × 4 行、history 上限 3。10 行 "R01".."R10" 各带 CRLF →
# 总行数 11（含末尾空行），保留 7 → 裁掉 4，可见区是 R08/R09/R10/空行。
#
# **本条不钉 `base_row`**：上游 `history_size()` 在到达上限后恒定，裁剪掉的
# 行数从 Grid 完全观测不到，`RowMeta` 因此无法推进 `base`（详见
# `terminal-refactor-06-open-issues.md` U6）。这里只钉「裁剪后可见内容正确 +
# 侧表自洽」这两件**确实成立**的事；修好 U6 之后再把 `base_row` 加回来。
add(
    case(
        id="scrollback-trim",
        title="历史裁剪后的可见内容与侧表自洽",
        priority="P0",
        rationale=(
            "blueprint 5.1：裁剪会让上游的行坐标整体 +k。装订线三列必须挂在绝对行号上，"
            "否则长跑会话里整列错位、而号码本身看起来仍然合法——最难发现的一类 bug。"
            "本条钉住裁剪后的可见内容与「侧表长度 = history + rows」的一致性。"
        ),
        setup={"term": "xterm-256color", "cols": 20, "rows": 4, "history_size": 3},
        actions=[feed("".join("R%02d\r\n" % i for i in range(1, 11)))],
        expect={
            "visible_lines": [line(0, "R08"), line(1, "R09"), line(2, "R10"), line(3, "")],
            "cursor": {"line": 3, "col": 0},
            "display_offset": 0,
            "history": 3,
            "assertions": [{"op": "abs_row_align"}],
        },
    )
)

# 9. osc133-command-blocks ────────────────────────────────────────────────
add(
    case(
        id="osc133-command-blocks",
        title="命令块标记与 RowMeta 关联",
        priority="P0",
        rationale=(
            "blueprint 4：行号 / 时间戳 / 折叠头三列要能按命令块聚合。"
            "A→B→C→D 四个标记必须落在「它出现那一刻」的光标行上，"
            "整段一起推进会让四个标记全落到最后一行。"
        ),
        setup={"term": "xterm-256color", "cols": 80, "rows": 24, "history_size": 1000},
        actions=[
            feed(ESC + "]133;A" + BEL),
            feed("$ "),
            feed(ESC + "]133;B" + BEL),
            feed("ls\r\n"),
            feed(ESC + "]133;C" + BEL),
            feed("file1 file2\r\n"),
            feed(ESC + "]133;D;0" + BEL),
        ],
        expect={
            "visible_lines": [line(0, "$ ls"), line(1, "file1 file2"), line(2, "")],
            "cursor": {"line": 2, "col": 0},
            "command_block_count": 1,
            "row_roles": [{"line": 0, "role": "prompt"}],
            "assertions": [{"op": "abs_row_align"}],
        },
    )
)

# 10. alt-screen-swap ─────────────────────────────────────────────────────
# 30 行输出 → history 7；回看 3；进 alt 后 offset 归 0；退出后回到 3。
_ALT_MAIN = "".join("line-%02d\r\n" % i for i in range(30))
add(
    case(
        id="alt-screen-swap",
        title="双 Grid 互换、滚动位置分别保存",
        priority="P1",
        rationale=(
            "S2：上游把 `display_offset` 存在 `Grid` 内部，进出 vim 后主屏回看位置"
            "天然恢复。这条把它变成可证伪的断言——若哪天改成把 offset 提到 `Term` 上，"
            "用户从 vim 退出时就会莫名跳回底部。"
        ),
        setup={"term": "xterm-256color", "cols": 80, "rows": 24, "history_size": 100},
        actions=[
            feed(_ALT_MAIN),
            scroll(3),
            check({"display_offset": 3, "alt": False}),
            feed(ESC + "[?1049h" + ESC + "[2J" + ESC + "[H" + "ALT"),
            check({"alt": True, "display_offset": 0, "visible_lines": [line(0, "ALT")]}),
            feed(ESC + "[?1049l"),
            check({"alt": False, "display_offset": 3}),
        ],
        expect={
            "alt": False,
            "display_offset": 3,
            "assertions": [{"op": "mode_unset", "mode": "ALT_SCREEN"}],
        },
    )
)

# 11. cursor-shape-visibility ─────────────────────────────────────────────
add(
    case(
        id="cursor-shape-visibility",
        title="DECSCUSR 形状与 DECTCEM 可见性",
        priority="P1",
        rationale=(
            "T6：产品决策是「用户配置优先于远端要求」，但 DECSCUSR 收到的形状仍要留在"
            "快照里（`cursor_kind`），否则切内核后这一路数据直接丢失，"
            "以后想支持「跟随应用」就没了依据。"
            "取值 0/1/2→块、3/4→下划线、5/6→竖线。**7..9（hollow block）上游未实现**，"
            "发了会被忽略并沿用上一次的形状——登记为债务，不影响本终端（形状取用户配置）。"
        ),
        setup={"term": "xterm-256color", "cols": 80, "rows": 24, "history_size": 1000},
        actions=[
            feed(ESC + "[1 q"),
            check({"cursor_shape": "block"}),
            feed(ESC + "[5 q"),
            check({"cursor_shape": "beam"}),
            feed(ESC + "[3 q"),
            check({"cursor_shape": "underline"}),
            feed(ESC + "[6 q"),
            check({"cursor_shape": "beam"}),
            feed(ESC + "[?25l"),
            check({"cursor_visible": False}),
            feed(ESC + "[?25h"),
            feed(ESC + "[2 q"),
        ],
        expect={
            "cursor_visible": True,
            "modes": ["SHOW_CURSOR"],
            "cursor_shape": "block",
        },
    )
)

# 12. bracketed-paste-mode ────────────────────────────────────────────────
add(
    case(
        id="bracketed-paste-mode",
        title="括号粘贴模式位",
        priority="P1",
        rationale=(
            "T2：内核这一侧只负责模式位；`200~`/`201~` 的包裹与「剥掉载荷里的控制字符」"
            "都是宿主行为，已在 `term-core::vt::paste_bytes_for` 的单测里钉住。"
            "这条夹具守的是「模式位别丢」——丢了就会往 vim 里粘一堆被当成命令的文本。"
        ),
        setup={"term": "xterm-256color", "cols": 80, "rows": 24, "history_size": 1000},
        actions=[
            feed(ESC + "[?2004h"),
            check({"modes": ["BRACKETED_PASTE"]}),
            feed("\u4e2d\u6587\u7c98\u8d34"),
            check({"modes": ["BRACKETED_PASTE"]}),
            feed(ESC + "[?2004l"),
        ],
        expect={
            "visible_lines": [line(0, "\u4e2d\u6587\u7c98\u8d34")],
            "assertions": [{"op": "mode_unset", "mode": "BRACKETED_PASTE"}],
        },
    )
)

# 13. sgr-colors-256 ──────────────────────────────────────────────────────
add(
    case(
        id="sgr-colors-256",
        title="256 色索引与 truecolor",
        priority="P1",
        rationale=(
            "xterm 主路径：调色板索引与 truecolor 必须各走各的通道，且 `SGR 0` 后回到默认色。"
            "这条同时是 `Snapshot` 颜色映射（上游 `Color` → 本 crate `CellColour`）的守卫——"
            "映射写错时屏幕只是「颜色不太对」，没有断言就永远发现不了。"
        ),
        setup={"term": "xterm-256color", "cols": 80, "rows": 24, "history_size": 1000},
        actions=[feed(ESC + "[38;5;196mA" + ESC + "[48;5;21mB" + ESC + "[38;2;1;2;3mC" + ESC + "[0mD")],
        expect={
            "visible_lines": [line(0, "ABCD")],
            "cursor": {"line": 0, "col": 4},
            "assertions": [
                {"op": "cell_fg", "line": 0, "col": 0, "value": "indexed:196"},
                {"op": "cell_bg", "line": 0, "col": 1, "value": "indexed:21"},
                {"op": "cell_fg", "line": 0, "col": 2, "value": "rgb:1,2,3"},
                {"op": "cell_fg", "line": 0, "col": 3, "value": "default"},
            ],
        },
    )
)

# 14. query-da-decrqm ─────────────────────────────────────────────────────
add(
    case(
        id="query-da-decrqm",
        title="DA / DSR / CPR / DECRQM / 尺寸查询应答",
        priority="P1",
        rationale=(
            "S3：查询应答的失败形态是静默降级——程序收不到应答就退回 16 色、退回"
            "按字符排版，屏幕上不报错，只「看起来不太对」。已实测过的四条字节写死；"
            "DA2 带版本串、`CSI 14t` 依赖宿主像素，二者登记为待捕获，不伪造。"
        ),
        setup={"term": "xterm-256color", "cols": 80, "rows": 24, "history_size": 1000},
        actions=[
            feed(ESC + "[c"),
            feed(ESC + "[5n"),
            feed(ESC + "[?1$p"),
            feed(ESC + "[18t"),
            feed(ESC + "[10;20H"),
            feed(ESC + "[6n"),
        ],
        expect={
            # 有序子串：应答流里必须按这个次序出现这些片段。
            "pty_writes": [
                ESC + "[?6c",
                ESC + "[0n",
                ESC + "[?1;2$y",
                ESC + "[8;24;80t",
                ESC + "[10;20R",
            ],
            "pending_upstream_capture": ["da2_reply", "csi14t_reply", "ocolor_reply"],
            "assertions": [{"op": "pty_write_count_at_least", "n": 5}],
        },
    )
)

# 15. osc133-preparse ─────────────────────────────────────────────────────
add(
    case(
        id="osc133-preparse",
        title="前置解析器：A/B/C/D + BEL/ST 两种终止 + chunk 切断",
        priority="P0",
        rationale=(
            "06 号文档 U1：前置解析器只能旁听、**不许改字节流**，且必须扛住 chunk 边界"
            "（PTY 一次 read 不保证完整序列）。这里把 A 切成两段喂，再分别用 BEL 与 ST 终止，"
            "最后核对屏幕内容一个字符都没被吃掉。"
        ),
        setup={"term": "xterm-256color", "cols": 80, "rows": 24, "history_size": 1000},
        actions=[
            feed(ESC + "]133;A"),  # 半条，未终止
            check({"command_block_count": 0}),
            feed(BEL),
            check({"command_block_count": 1, "row_roles": [{"line": 0, "role": "prompt"}]}),
            feed("$ "),
            feed(ESC + "]133;B" + ST),
            feed("x\r\n"),
            feed(ESC + "]133;C" + BEL),
            feed("out\r\n"),
            feed(ESC + "]133;D;1" + BEL),
        ],
        expect={
            "visible_lines": [line(0, "$ x"), line(1, "out"), line(2, "")],
            "cursor": {"line": 2, "col": 0},
            "command_block_count": 1,
            "row_roles": [{"line": 0, "role": "prompt"}],
            "assertions": [{"op": "abs_row_align"}],
        },
    )
)

# 16. child-exit-drain ────────────────────────────────────────────────────
# 200 行 "line-NNN"，每行 8 字符（`line-` + 3 位）→ 1600 个非空格字符。
# 总行数 201（含末尾空行），rows=24 → 可见 177..200：23 行内容 + 1 行空。
_DRAIN = "".join("line-%03d\r\n" % i for i in range(200))
add(
    case(
        id="child-exit-drain",
        title="chunk 边界与子进程退出后尾部输出不丢",
        priority="P0",
        rationale=(
            "06 号文档 U2：子进程退出瞬间的最后一屏最容易丢——要么读循环先看到 EOF、"
            "要么 chunk 尾巴被当成半条序列丢掉。夹具按 64 字节硬切喂入，再核对字符总数"
            "与末屏内容，任何「吃字节」的实现都会立刻红。"
        ),
        setup={"term": "xterm-256color", "cols": 80, "rows": 24, "history_size": 1000},
        actions=feed_chunked(_DRAIN, 64),
        expect={
            "visible_lines": [line(i, "line-%03d" % (177 + i)) for i in range(23)] + [line(23, "")],
            "cursor": {"line": 23, "col": 0},
            "display_offset": 0,
            "content_chars": 1600,
            "assertions": [{"op": "abs_row_align"}],
        },
    )
)


def main():
    os.makedirs(CASES, exist_ok=True)
    ids = set()
    for c in CASES_LIST:
        if c["id"] in ids:
            raise SystemExit("重复 id: %s" % c["id"])
        ids.add(c["id"])
        path = os.path.join(CASES, c["id"] + ".json")
        with open(path, "w", encoding="utf-8") as f:
            json.dump(c, f, ensure_ascii=False, indent=2)
            f.write("\n")
    print("写入 %d 份夹具到 %s" % (len(ids), CASES))
    for c in CASES_LIST:
        print("  %-24s %s" % (c["id"], c["priority"]))


if __name__ == "__main__":
    main()
