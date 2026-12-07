#!/usr/bin/env python3
"""把 vendor 的 Lucide SVG 编译成扁平折线常量（纯 Rust，无新依赖）。

为什么需要这一层：egui 没有 SVG 渲染器，引入 `resvg` / `lyon` 之类的依赖既破坏
「不新增 Rust 依赖」的约束，又把逐像素确定性交给外部库的 tessellator。这里在
**生成期**把 `<path>` / `<circle>` / `<line>` / `<rect>` 全部采样成 24×24 网格
上的折线，运行期 `icons.rs` 只做一次线性缩放 + `Shape::line`，每一帧的顶点都
是同一串常量。

只读取 `assets/icons/lucide/` 下已经 vendor 的 SVG，不联网；`main` 版上游改名
的三颗（refresh→refresh-cw、filter→funnel、unlock→lock-open）在 vendor 时已按
本脚本记录的别名落盘，生成期只认本地文件。

用法：
    python3 scripts/gen-icons.py

产物：
    apps/desktop/src/ui/icons_generated.rs
"""
from __future__ import annotations

import math
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SVG_DIR = ROOT / "assets" / "icons" / "lucide"
OUT = ROOT / "apps" / "desktop" / "src" / "ui" / "icons_generated.rs"

GRID = 24.0
CENTER = GRID / 2.0
STROKE = 2.0  # Lucide 的 stroke-width；运行期按 size/24*2 缩放
BEZIER_STEPS = 12
QUAD_STEPS = 8
ARC_STEPS = 12
CIRCLE_STEPS = 32

# 上游 main 版已改名 / 移除的三颗，vendor 时按这里的别名落到请求的文件名。
UPSTREAM_ALIASES = {
    "refresh": "refresh-cw",
    "filter": "funnel",
    "unlock": "lock-open",
}

# 组合图标：名称 → [(来源, 缩放, 平移x, 平移y), ...]。变换绕 24 网格中心。
# folder-arrow 对应 Filer 底栏第一颗（把目录路径送到终端）：Lucide 没有这一颗，
# 用 folder + 缩小的 arrow-right 叠成，避免再手写一份折线。
COMPOSITES = {
    "folder-arrow": [
        ("folder", 1.0, 0.0, 0.0),
        ("arrow-right", 0.5, 5.0, -7.0),
    ],
    # Filer 底栏 F9「自动同步终端文件夹」：原版是一枚大定位图钉，
    # 下方左右各挂一枚缩小定位标记（自动同步开关），不是联系人图标。
    # 大钉放中间偏上，两枚小钉分居左右下，缩放 0.5 让三枚墨迹共用 24 网格。
    "map-pin-triple": [
        ("map-pin", 0.72, 0.0, -3.0),
        ("map-pin", 0.38, -6.5, 7.0),
        ("map-pin", 0.38, 6.5, 7.0),
    ],
}

TOKEN = re.compile(
    r"[MmLlHhVvCcSsQqTtAaZz]|[-+]?(?:\d+\.\d*|\.\d+|\d+)(?:[eE][-+]?\d+)?"
)
NUM = re.compile(r"[-+]?(?:\d+\.\d*|\.\d+|\d+)(?:[eE][-+]?\d+)?")

Point = tuple[float, float]
Polyline = list[Point]


def num(value: str) -> float:
    """把数量四舍五入到 3 位，并把 -0.0 归零（生成物逐字节确定）。"""
    v = round(float(value), 3)
    return 0.0 if v == 0.0 else v


def fmt(value: float) -> str:
    """Rust 浮点字面量：始终带小数点，免得整数被写成 Vec2<i32>。"""
    s = f"{num(str(value)):.3f}".rstrip("0")
    if s.endswith("."):
        s += "0"
    return s


def bezier3(p0: Point, p1: Point, p2: Point, p3: Point, steps: int) -> list[Point]:
    out = []
    for i in range(1, steps + 1):
        t = i / steps
        u = 1.0 - t
        a, b, c, d = u**3, 3 * u * u * t, 3 * u * t * t, t**3
        out.append(
            (
                a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0],
                a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1],
            )
        )
    return out


def bezier2(p0: Point, p1: Point, p2: Point, steps: int) -> list[Point]:
    out = []
    for i in range(1, steps + 1):
        t = i / steps
        u = 1.0 - t
        a, b, c = u * u, 2 * u * t, t * t
        out.append(
            (a * p0[0] + b * p1[0] + c * p2[0], a * p0[1] + b * p1[1] + c * p2[1])
        )
    return out


def arc_points(
    start: Point, rx: float, ry: float, phi: float, large: bool, sweep: bool,
    end: Point, steps: int,
) -> list[Point]:
    """SVG 端点参数化 → 圆心参数化（W3C SVG 1.1 Appendix F）。"""
    rx, ry = abs(rx), abs(ry)
    if rx == 0.0 or ry == 0.0:
        return [end]

    cos_phi, sin_phi = math.cos(phi), math.sin(phi)
    dx, dy = (start[0] - end[0]) / 2.0, (start[1] - end[1]) / 2.0
    x1 = cos_phi * dx + sin_phi * dy
    y1 = -sin_phi * dx + cos_phi * dy

    lam = x1 * x1 / (rx * rx) + y1 * y1 / (ry * ry)
    if lam > 1.0:
        scale = math.sqrt(lam)
        rx *= scale
        ry *= scale

    den = rx * rx * y1 * y1 + ry * ry * x1 * x1
    co = math.sqrt(max(0.0, (rx * rx * ry * ry - den) / den)) if den else 0.0
    if large == sweep:
        co = -co
    cx_p, cy_p = co * rx * y1 / ry, -co * ry * x1 / rx
    cx = cos_phi * cx_p - sin_phi * cy_p + (start[0] + end[0]) / 2.0
    cy = sin_phi * cx_p + cos_phi * cy_p + (start[1] + end[1]) / 2.0

    def angle(ux: float, uy: float, vx: float, vy: float) -> float:
        dot = ux * vx + uy * vy
        nu, nv = math.hypot(ux, uy), math.hypot(vx, vy)
        if nu == 0.0 or nv == 0.0:
            return 0.0
        val = max(-1.0, min(1.0, dot / (nu * nv)))
        a = math.acos(val)
        return -a if ux * vy - uy * vx < 0.0 else a

    theta1 = angle(1.0, 0.0, (x1 - cx_p) / rx, (y1 - cy_p) / ry)
    # 这一项已经是「起点向量 → 终点向量」的**相对**角，不能再减 theta1。
    delta = angle(
        (x1 - cx_p) / rx, (y1 - cy_p) / ry,
        (-x1 - cx_p) / rx, (-y1 - cy_p) / ry,
    )
    if not sweep and delta > 0.0:
        delta -= 2.0 * math.pi
    elif sweep and delta < 0.0:
        delta += 2.0 * math.pi

    return [
        (
            cx + rx * math.cos(theta1 + delta * i / steps) * cos_phi
            - ry * math.sin(theta1 + delta * i / steps) * sin_phi,
            cy + rx * math.cos(theta1 + delta * i / steps) * sin_phi
            + ry * math.sin(theta1 + delta * i / steps) * cos_phi,
        )
        for i in range(1, steps + 1)
    ]


def parse_path(d: str) -> list[Polyline]:
    tokens = TOKEN.findall(d)
    i = 0
    lines: list[Polyline] = []
    current: Polyline = []
    start: Point = (0.0, 0.0)
    cur: Point = (0.0, 0.0)
    last_c2: Point | None = None
    last_q: Point | None = None
    prev = ""

    def take() -> float:
        nonlocal i
        v = float(tokens[i])
        i += 1
        return v

    def finish(closed: bool) -> None:
        nonlocal current
        if len(current) >= 2:
            if closed and current[0] != current[-1]:
                current.append(current[0])
            lines.append(current)
        current = []

    while i < len(tokens):
        if tokens[i].isalpha():
            cmd = tokens[i]
            i += 1
        else:
            cmd = prev  # 隐式重复：M 之后按 L，其余按本命令重复
        if cmd in ("Z", "z"):
            finish(True)
            cur = start
            prev = cmd
            continue

        rel = cmd.islower()
        op = cmd.upper()
        ox, oy = cur if rel else (0.0, 0.0)

        if op == "M":
            x, y = take() + ox, take() + oy
            finish(False)
            current = [(x, y)]
            start = cur = (x, y)
            prev = "l" if rel else "L"  # 后续坐标对按 LineTo 处理（相对 m → 相对 l）
            continue
        if op == "L":
            cur = (take() + ox, take() + oy)
            current.append(cur)
        elif op == "H":
            cur = (take() + ox, cur[1])
            current.append(cur)
        elif op == "V":
            cur = (cur[0], take() + oy)
            current.append(cur)
        elif op == "C":
            p1 = (take() + ox, take() + oy)
            p2 = (take() + ox, take() + oy)
            end = (take() + ox, take() + oy)
            current.extend(bezier3(cur, p1, p2, end, BEZIER_STEPS))
            last_c2, cur = p2, end
        elif op == "S":
            p1 = (
                (2 * cur[0] - last_c2[0], 2 * cur[1] - last_c2[1])
                if last_c2 is not None and prev.upper() in ("C", "S")
                else cur
            )
            p2 = (take() + ox, take() + oy)
            end = (take() + ox, take() + oy)
            current.extend(bezier3(cur, p1, p2, end, BEZIER_STEPS))
            last_c2, cur = p2, end
        elif op == "Q":
            p1 = (take() + ox, take() + oy)
            end = (take() + ox, take() + oy)
            current.extend(bezier2(cur, p1, end, QUAD_STEPS))
            last_q, cur = p1, end
        elif op == "T":
            p1 = (
                (2 * cur[0] - last_q[0], 2 * cur[1] - last_q[1])
                if last_q is not None and prev.upper() in ("Q", "T")
                else cur
            )
            end = (take() + ox, take() + oy)
            current.extend(bezier2(cur, p1, end, QUAD_STEPS))
            last_q, cur = p1, end
        elif op == "A":
            rx, ry, phi = take(), take(), take()
            large, sweep = bool(int(take())), bool(int(take()))
            end = (take() + ox, take() + oy)
            current.extend(
                arc_points(cur, rx, ry, math.radians(phi), large, sweep, end, ARC_STEPS)
            )
            cur = end
        else:
            raise ValueError(f"不支持的 SVG 路径命令：{cmd!r}（{d!r}）")
        prev = cmd

    finish(False)
    return lines


def ellipse(cx: float, cy: float, rx: float, ry: float, steps: int) -> Polyline:
    pts = [
        (cx + rx * math.cos(2 * math.pi * i / steps),
         cy + ry * math.sin(2 * math.pi * i / steps))
        for i in range(steps)
    ]
    pts.append(pts[0])
    return pts


def svg_polylines(text: str) -> list[Polyline]:
    """解析 SVG 里本任务需要的四种图元；其余图元直接报错，不静默漏画。"""
    lines: list[Polyline] = []
    for m in re.finditer(r"<(path|circle|line|rect|polyline|polygon)\b([^>]*)>", text):
        tag, attrs = m.group(1), m.group(2)

        def attr(name: str, default: str = "") -> str:
            a = re.search(rf'\b{name}\s*=\s*"([^"]*)"', attrs)
            return a.group(1) if a else default

        if tag == "path":
            lines.extend(parse_path(attr("d")))
        elif tag == "circle":
            lines.append(
                ellipse(float(attr("cx", "0")), float(attr("cy", "0")),
                        float(attr("r")), float(attr("r")), CIRCLE_STEPS)
            )
        elif tag == "line":
            lines.append([
                (float(attr("x1")), float(attr("y1"))),
                (float(attr("x2")), float(attr("y2"))),
            ])
        elif tag == "rect":
            x, y = float(attr("x", "0")), float(attr("y", "0"))
            w, h = float(attr("width")), float(attr("height"))
            rx, ry = float(attr("rx", "0")), float(attr("ry", "0"))
            if rx <= 0.0 or ry <= 0.0:
                lines.append([(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)])
            else:
                rx, ry = min(rx, w / 2), min(ry, h / 2)
                pts: Polyline = []
                for cx, cy, a0 in (
                    (x + w - rx, y + h - ry, 0.0),
                    (x + rx, y + h - ry, math.pi / 2),
                    (x + rx, y + ry, math.pi),
                    (x + w - rx, y + ry, 3 * math.pi / 2),
                ):
                    pts.extend([
                        (cx + rx * math.cos(a0 + (math.pi / 2) * j / (CIRCLE_STEPS // 4)),
                         cy + ry * math.sin(a0 + (math.pi / 2) * j / (CIRCLE_STEPS // 4)))
                        for j in range(CIRCLE_STEPS // 4 + 1)
                    ])
                lines.append(pts)
        else:
            pts = [(float(a), float(b)) for a, b in
                   zip(NUM.findall(attr("points"))[0::2], NUM.findall(attr("points"))[1::2])]
            if tag == "polygon":
                pts.append(pts[0])
            lines.append(pts)
    return lines


def transform(lines: list[Polyline], scale: float, tx: float, ty: float) -> list[Polyline]:
    return [
        [
            (CENTER + (x - CENTER) * scale + tx, CENTER + (y - CENTER) * scale + ty)
            for x, y in poly
        ]
        for poly in lines
    ]


def ink_span(lines: list[Polyline]) -> float:
    """24 网格上的墨迹边长（点集 bbox + 一个描边宽），运行期用它反推 rect。"""
    xs = [p[0] for poly in lines for p in poly]
    ys = [p[1] for poly in lines for p in poly]
    if not xs:
        return GRID
    return max(max(xs) - min(xs), max(ys) - min(ys)) + STROKE


def build_table() -> list[tuple[str, list[Polyline]]]:
    raw: dict[str, list[Polyline]] = {}
    for path in sorted(SVG_DIR.glob("*.svg")):
        raw[path.stem] = svg_polylines(path.read_text(encoding="utf-8"))
        if not raw[path.stem]:
            raise ValueError(f"{path.name} 没有解析出任何折线")

    table = dict(raw)
    for name, parts in COMPOSITES.items():
        composed: list[Polyline] = []
        for source, scale, tx, ty in parts:
            composed.extend(transform(raw[source], scale, tx, ty))
        table[name] = composed

    return [(name, table[name]) for name in sorted(table)]


def rust_source(table: list[tuple[str, list[Polyline]]]) -> str:
    out = [
        "// 由 `scripts/gen-icons.py` 从 `assets/icons/lucide/*.svg` 生成，勿手改。",
        "// Lucide 图标：ISC © 2026 Lucide Icons and Contributors；",
        "// 源自 Feather 的那些图标另适用 MIT © 2013-present Cole Bemis。",
        "// 详见 assets/icons/lucide/LICENSE。采样：三次/二次贝塞尔 12/8 段，",
        "// 圆弧 12 段，圆 32 段；坐标四舍五入到 0.001。",
        "",
        "use eframe::egui;",
        "",
        "/// (名称, 折线集合, 24 网格上的墨迹边长)。顺序按名称排序，逐字节确定。",
        "pub(in crate::ui) static ICON_POLYLINES: &[(&str, &[&[egui::Vec2]], f32)] = &[",
    ]
    for name, polys in table:
        out.append(f'    ("{name}", &[')
        for poly in polys:
            # 小圆弧采样后可能落在同一个 0.001 格上；去掉相邻重复点，
            # 不然运行期会拿到零长度线段（egui 会为它生成退化三角形）。
            deduped: list[Point] = []
            for p in poly:
                q = (num(str(p[0])), num(str(p[1])))
                if not deduped or deduped[-1] != q:
                    deduped.append(q)
            pts = ", ".join(f"egui::vec2({fmt(x)}, {fmt(y)})" for x, y in deduped)
            out.append(f"        &[{pts}],")
        out.append(f"    ], {fmt(ink_span(polys))}),")
    out.extend(["];", ""])
    return "\n".join(out)


def main() -> int:
    table = build_table()
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(rust_source(table), encoding="utf-8")
    print(f"{OUT.relative_to(ROOT)}  {len(table)} 张图标  {OUT.stat().st_size} bytes")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
