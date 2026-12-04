//! 工具行与工具栏面板上的小图形：抓手、窗口三态、下拉箭头、面包屑箭头、(i)。
//!
//! # 为什么全部是绘图原语
//!
//! 视觉基线里这些是 1 px 描边的几何图形，字体里没有对应字形；用 emoji 或 `⚙`
//! 之类还要赌字体覆盖，而且渲染出来大小随字体走，对不齐基线。与
//! `session_icons.rs` / `menu_tools.rs` 同一原则：**能画就不排字**。
//!
//! # 窗口三态的几何（逐像素量自视觉基线，2×→逻辑点）
//!
//! ```text
//! 盒子      10.5 × 12      不是正方形：右上角挂符号，整坨墨迹因此偏高偏宽
//! 上 / 右边 各裁掉同样长     给角上的符号让出位置，两段裁线在角上对称
//! 左 / 下边 通高 / 通宽
//! 三角切角  0.8            这个尺寸上斜切与圆角分不出来，一条折线就够
//! 符号圆心  矩形右上角交点，臂长 ±3.25（与两条轮廓线同轴，线尾留空隙）
//! ```
//!
//! 1:1 对照 owner 原版：符号的**几何中心就落在窗口轮廓的右上角交点**上——
//! 加号的横臂与上边共线、竖臂与右边共线；轮廓在角上各裁掉 [`BADGE_NOTCH`]，
//! 线尾与符号臂之间留一小段空隙。`+` / `×` / `○` 共用 [`paint_window_badge`]
//! 与同一组常量，三颗的裁线长度、符号中心完全一致。早先「外移 3 点」与
//! 「符号缩在缺口正方形中心」两版口径均已作废，本轮按原版 1:1。

use crate::ui::*;
use term_core::theme::CHROME_SCALE;

use super::tool_bar::PANEL_DX;

/// 抓手比图标暗一档：视觉基线采样 `#6C6C6C`，而图标是 `#A1A1A1`。
/// 抓手是「装饰」不是「按钮」，同色会让它看起来可以点。
const GRIP_INK: u8 = 0x6C;

/// 右上角符号的臂长：原版 1:1 像素量出横臂约 7 px（±3.25），不是 ±2.5。
pub(super) const BADGE_ARM: f32 = 3.25;

/// 叉号臂长：原版比加号短一圈（约 ±2），圆圈半径同理。
const CROSS_ARM: f32 = 2.0;
const RING_R: f32 = 2.5;

/// 窗口盒子的高：原版 1:1 像素量出 13 px（宽 10.5、高 12）。
const BADGE_BOX_H: f32 = 12.0;

/// 窗口轮廓上边 / 右边在右上角各裁掉的长度：原版里两条边对称收笔，
/// 给骑在角上的符号让位。比臂长 [`BADGE_ARM`] 大一圈，线尾与符号之间留空隙；
/// 三颗共用这一个常量，裁线长度完全相同。
const BADGE_NOTCH: f32 = 5.0;

// ── 面板段内部：相对面板左缘 ──
pub(super) const INFO_CX: f32 = 15.25;
pub(super) const INFO_SIZE: f32 = 15.5;
const SEP_X: f32 = 32.5;
const SEP_H: f32 = 12.0;
const CRUMB_X0: f32 = 45.5;
const ARROW_W: f32 = 4.0;
const ARROW_H: f32 = 4.0;
/// 箭头 → 文字的间隙（视觉基线 15.5）。
const ARROW_GAP: f32 = 15.5;
/// 文字 → 下一个箭头的间隙（视觉基线 14.5）。
const CRUMB_GAP: f32 = 14.5;

/// 把图标盒摆进点按区：**墨迹**（盒子 + 骑在右上角交点上的符号）居中，盒子
/// 本身往左下各让半个臂长，整体才不会相对点按区漂移。
pub(super) fn icon_in(slot: egui::Rect) -> egui::Rect {
    const W: f32 = 10.5;
    let over = BADGE_ARM;
    let ink = egui::vec2(W + over, BADGE_BOX_H + over);
    egui::Rect::from_min_size(
        egui::pos2(slot.center().x - ink.x / 2.0, slot.center().y - ink.y / 2.0 + over),
        egui::vec2(W, BADGE_BOX_H),
    )
}

/// 图元坐标判据（测试用）：符号圆心相对矩形右上角交点的横 / 纵偏移、裁线长度。
#[cfg(test)]
pub(super) fn badge_geometry() -> (f32, f32, f32) {
    let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(10.5, BADGE_BOX_H));
    let k = badge_center(r);
    (k.x - r.right(), r.top() - k.y, BADGE_NOTCH)
}

/// 拖动抓手：2 列 × 5 行小方块（视觉基线 2×2 点、横向 1 点间隙、纵向 1.75）。
pub(super) fn paint_grip(p: &egui::Painter, r: egui::Rect) {
    let c = egui::Color32::from_rgb(GRIP_INK, GRIP_INK, GRIP_INK);
    const DOT: f32 = 2.0;
    const GAP_X: f32 = 1.0;
    const GAP_Y: f32 = 1.75;
    for col in 0..2 {
        for row in 0..5 {
            let x = r.left() + col as f32 * (DOT + GAP_X);
            let y = r.top() + row as f32 * (DOT + GAP_Y);
            p.rect_filled(
                egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(DOT, DOT)),
                0.0,
                c,
            );
        }
    }
}

/// 三颗窗口徽标共用的字形：轮廓和缺口坐标完全相同，只换缺口里的那一笔。
#[derive(Clone, Copy)]
pub(super) enum BadgeGlyph {
    Plus,
    Cross,
    Ring,
}

/// 符号圆心：矩形右上角交点（横臂与上边共线、竖臂与右边共线）。
fn badge_center(r: egui::Rect) -> egui::Pos2 {
    egui::pos2(r.right(), r.top())
}

/// `+` / `×` / `○` 共用的唯一起笔路径：
/// 上边收在 `rt - BADGE_NOTCH`、右边收在 `t + BADGE_NOTCH`（裁掉的长度一致），
/// 符号画在矩形右上角交点上；臂长比裁线长度小一圈，线尾与符号之间留空隙。
fn paint_window_badge(p: &egui::Painter, r: egui::Rect, c: egui::Color32, glyph: BadgeGlyph) {
    const K: f32 = 0.8;
    let (l, t, rt, b) = (r.left(), r.top(), r.right(), r.bottom());
    p.add(egui::Shape::line(
        vec![
            egui::pos2(rt, t + BADGE_NOTCH),
            egui::pos2(rt, b - K),
            egui::pos2(rt - K, b),
            egui::pos2(l + K, b),
            egui::pos2(l, b - K),
            egui::pos2(l, t + K),
            egui::pos2(l + K, t),
            egui::pos2(rt - BADGE_NOTCH, t),
        ],
        egui::Stroke::new(1.0, c),
    ));
    let st = egui::Stroke::new(1.0, c);
    let k = badge_center(r);
    let a = BADGE_ARM;
    match glyph {
        BadgeGlyph::Plus => {
            p.line_segment([egui::pos2(k.x - a, k.y), egui::pos2(k.x + a, k.y)], st);
            p.line_segment([egui::pos2(k.x, k.y - a), egui::pos2(k.x, k.y + a)], st);
        }
        BadgeGlyph::Cross => {
            let a = CROSS_ARM;
            p.line_segment(
                [egui::pos2(k.x - a, k.y - a), egui::pos2(k.x + a, k.y + a)],
                st,
            );
            p.line_segment(
                [egui::pos2(k.x - a, k.y + a), egui::pos2(k.x + a, k.y - a)],
                st,
            );
        }
        BadgeGlyph::Ring => {
            p.circle_stroke(k, RING_R, st);
        }
    }
}

/// 窗口 + 加号：新会话。
pub(super) fn paint_window_plus(p: &egui::Painter, r: egui::Rect, c: egui::Color32) {
    paint_window_badge(p, r, c, BadgeGlyph::Plus);
}

/// 窗口 + 叉：断开。
pub(super) fn paint_window_cross(p: &egui::Painter, r: egui::Rect, c: egui::Color32) {
    paint_window_badge(p, r, c, BadgeGlyph::Cross);
}

/// 窗口 + 圆圈：连接。
pub(super) fn paint_window_ring(p: &egui::Painter, r: egui::Rect, c: egui::Color32) {
    paint_window_badge(p, r, c, BadgeGlyph::Ring);
}

/// 下拉三角（实心，朝下）。
pub(super) fn paint_caret(p: &egui::Painter, r: egui::Rect, c: egui::Color32) {
    p.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(r.left(), r.top()),
            egui::pos2(r.right(), r.top()),
            egui::pos2(r.center().x, r.bottom()),
        ],
        c,
        egui::Stroke::NONE,
    ));
}

/// 面包屑之间的三角（实心，朝右）。
pub(super) fn paint_crumb_arrow(p: &egui::Painter, r: egui::Rect, c: egui::Color32) {
    p.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(r.left(), r.top()),
            egui::pos2(r.right(), r.center().y),
            egui::pos2(r.left(), r.bottom()),
        ],
        c,
        egui::Stroke::NONE,
    ));
}

/// 圆圈 + 小写 i。
pub(super) fn paint_info(p: &egui::Painter, r: egui::Rect, c: egui::Color32) {
    p.circle_stroke(r.center(), 0.46 * r.width(), egui::Stroke::new(1.0, c));
    let cx = r.center().x;
    p.rect_filled(
        egui::Rect::from_center_size(
            egui::pos2(cx, r.center().y - 0.20 * r.height()),
            egui::vec2(1.4, 1.4),
        ),
        0.0,
        c,
    );
    p.line_segment(
        [
            egui::pos2(cx, r.center().y - 0.02 * r.height()),
            egui::pos2(cx, r.center().y + 0.24 * r.height()),
        ],
        egui::Stroke::new(1.4, c),
    );
}

// ── 底色 ──────────────────────────────────────────────────────────────────

/// 整条的底：左段（抓手 + 按钮组）读 `dialog`，读起来就像「按钮坐在窗格上」；
/// 右段由 [`paint_panel`] 铺 `tab`。两段只是同一块不同深浅，不是两个控件。
pub(super) fn paint_strip(p: &egui::Painter, rect: egui::Rect) {
    let split = rect.left() + PANEL_DX;
    p.rect_filled(
        egui::Rect::from_min_max(rect.min, egui::pos2(split, rect.bottom())),
        0.0,
        crate::theme::chrome(CHROME_SCALE.dialog),
    );
}

/// 面板段：`#333333` 底 + (i) + 竖线 + 面包屑。
pub(super) fn paint_panel(p: &egui::Painter, rect: egui::Rect, crumbs: &[String], font: &egui::FontId) {
    p.rect_filled(rect, 0.0, crate::theme::chrome(CHROME_SCALE.tab));
    let icon_c = chrome_icon();
    let text_c = crate::theme::chrome(CHROME_SCALE.text);

    let info = egui::Rect::from_center_size(
        egui::pos2(rect.left() + INFO_CX, rect.center().y),
        egui::vec2(INFO_SIZE, INFO_SIZE),
    );
    paint_info(p, info, icon_c);

    let sx = rect.left() + SEP_X;
    p.line_segment(
        [
            egui::pos2(sx, rect.center().y - SEP_H / 2.0),
            egui::pos2(sx, rect.center().y + SEP_H / 2.0),
        ],
        egui::Stroke::new(1.0, crate::theme::chrome(CHROME_SCALE.border)),
    );

    // 面包屑：`▸ 分组 ▸ 会话`。箭头**每段都有**（含第一段），视觉基线是这么画的。
    let mut x = rect.left() + CRUMB_X0;
    for part in crumbs {
        paint_crumb_arrow(
            p,
            egui::Rect::from_center_size(
                egui::pos2(x + ARROW_W / 2.0, rect.center().y + 1.0),
                egui::vec2(ARROW_W, ARROW_H),
            ),
            text_c,
        );
        x += ARROW_W + ARROW_GAP;
        let g = p.layout_no_wrap(part.clone(), font.clone(), text_c);
        p.galley(
            egui::pos2(x, rect.center().y - g.size().y / 2.0),
            g.clone(),
            text_c,
        );
        x += g.size().x + CRUMB_GAP;
    }
}

// ── 面包屑右端三颗 ──────────────────────────────────────────────────────────

/// 右端 `>` / `▾` 两颗方形按钮的边长（命中正方形，不是通高竖条）。
pub(super) const TAIL_BTN: f32 = 18.0;

pub(super) fn square_at(cx: f32, cy: f32) -> egui::Rect {
    egui::Rect::from_center_size(egui::pos2(cx, cy), egui::vec2(TAIL_BTN, TAIL_BTN))
}

/// 方形按钮：hover 铺遮罩 + 描边，未悬停也能看出它是一颗独立按钮。
pub(super) fn square_button(ui: &mut egui::Ui, id: egui::Id, rect: egui::Rect) -> egui::Response {
    let resp = ui.interact(rect, id, egui::Sense::click());
    let p = ui.painter();
    if resp.hovered() || resp.is_pointer_button_down_on() {
        p.rect_filled(rect.shrink(2.0), 2.0, crate::theme::chrome(CHROME_SCALE.hover));
    }
    p.rect_stroke(
        rect.shrink(1.0),
        2.0,
        egui::Stroke::new(1.0, crate::theme::chrome(CHROME_SCALE.border)), egui::StrokeKind::Outside
    );
    resp
}

pub(super) fn paint_greater(p: &egui::Painter, r: egui::Rect, c: egui::Color32) {
    let (cx, cy) = (r.center().x, r.center().y);
    let stroke = egui::Stroke::new(1.2, c);
    p.line_segment([egui::pos2(cx - 3.0, cy - 5.0), egui::pos2(cx + 3.0, cy)], stroke);
    p.line_segment([egui::pos2(cx + 3.0, cy), egui::pos2(cx - 3.0, cy + 5.0)], stroke);
}

pub(super) fn paint_vee(p: &egui::Painter, r: egui::Rect, c: egui::Color32) {
    let (cx, cy) = (r.center().x, r.center().y);
    let stroke = egui::Stroke::new(1.2, c);
    p.line_segment([egui::pos2(cx - 4.0, cy - 2.0), egui::pos2(cx, cy + 2.0)], stroke);
    p.line_segment([egui::pos2(cx, cy + 2.0), egui::pos2(cx + 4.0, cy - 2.0)], stroke);
}

pub(super) fn paint_kebab(p: &egui::Painter, r: egui::Rect, c: egui::Color32) {
    for dy in [-4.5, 0.0, 4.5] {
        p.circle_filled(egui::pos2(r.center().x, r.center().y + dy), 1.1, c);
    }
}

pub(super) fn chrome_icon() -> egui::Color32 {
    crate::theme::chrome(CHROME_SCALE.icon)
}
