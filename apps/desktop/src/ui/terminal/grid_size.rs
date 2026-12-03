//! 终端网格的**唯一**尺寸计算点：一块矩形 + 字体度量 → 列数与行数。
//!
//! # 为什么要单独一个文件
//!
//! 这套数原先写在 `pane.rs::draw_tab` 里，和键鼠 / 折叠 / 预览 / 右键菜单挤在同一个
//! 600 行的函数里。问题不是行数——是**口径漂移**：算给 PTY 的 `cols` 与画到屏幕上的
//! 列宽是两套数，于是同一行内容在两块不同的 x 上。把计算抽成纯函数之后：
//!
//! - 调用点只剩一处（`draw_tab`），`cols` / `rows` / `start_x` 三样必然同源；
//! - 判据可以直接在单测里喂矩形与度量，不必拉起 egui 与 PTY。
//!
//! # 一条不变式
//!
//! **一帧之内 `geom.cols == image.cols`**。内核只被这一对 `(cols, rows)` resize 过，
//! 而它产出的快照 `cols` 就是这两个参数本身（`vt::resize` 不再自行夹取，见
//! `vt::resize` 的注释），所以两数相等。过去 `pane_body` 从 `image.cols` 反推列宽、
//! `pane_pointer` 又用本帧 `geom.cols` 判命中，两者一旦不同，折行宽度与鼠标点到的
//! 列就各说一套。

use term_core::config::{MAX_COLS, MAX_ROWS};

/// 网格四周的留白（点），与 `crate::ui::GRID_PAD` 同一份常量。
use crate::ui::GRID_PAD;


/// 尺寸计算的全部输入。全部是 `Copy`，所以调用点不必为它借用任何东西。
#[derive(Clone, Copy, Debug)]
pub(super) struct GridSizeInput {
    /// 终端区矩形（`available_rect_before_wrap()`）。
    pub rect_w: f32,
    pub rect_h: f32,
    /// 一个字符格的像素尺寸（字体度量结果）。
    pub cell_w: f32,
    pub cell_h: f32,
    /// 左边栏（时间戳 / 行号 / 符号 / 折叠）占的像素宽。
    pub margin_w: f32,
    /// 右侧滚动条轨道占的像素宽。**要扣**：原版把正文列数算到窗口右缘之前的
    /// 轨道为止，轨道盖住的那一列不算内容（owner 实测：1534px 窗 84 列、
    /// 1856px 窗 106 列，162px 差 = 22 列，1:1 跟随）。
    pub scrollbar_w: f32,
    /// 覆盖层要预留的高度（点）。`CentralPanel` 之后才声明的浮层——传输进度行、
    /// 底带展开态——过去盖在正文上而正文仍把它们那几行算进 `rows`，于是 PTY
    /// 上报的行数比屏幕上真能看见的多。这里让它们**不参与**行数。
    pub overlay_h: f32,
}

/// 尺寸计算的全部输出。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct GridSize {
    pub cols: usize,
    pub rows: usize,
}
impl GridSizeInput {
    /// 计算本帧的行列数。
    ///
    /// 口径：可用高 = 矩形高 − 上下留白 − 覆盖层预留；可用宽 = 矩形宽 − 左右留白 −
    /// 左边栏 − 滚动条。两者各夹到自己的下限后向下取整成整数格。
    ///
    /// **上界**夹到 `MAX_COLS` / `MAX_ROWS`（与会话对话框的窗口尺寸上限同一份常量），
    /// 但**下限**是这里唯一的地板：`MIN_COLS = 8` / `MIN_ROWS = 2`，与内核
    /// `vt::resize` 共用一套。过去 UI 侧夹到 2 列 / `cell_w * 10`、内核夹到 8 列：
    /// 两套地板意味着 UI 算出 2 列、内核当成 8 列——「画的列宽」与「算给 PTY 的列宽」
    /// 从这里分家。
    pub(super) fn measure(self) -> GridSize {
        let cell_w = self.cell_w.max(MIN_CELL_W);
        let cell_h = self.cell_h.max(MIN_CELL_H);

        // 上下留白先扣；覆盖层预留扣完，行数才等于屏幕上真能看见的行数。
        let avail_h = (self.rect_h - GRID_PAD * 2.0 - self.overlay_h.max(0.0))
            .max(cell_h * MIN_ROWS as f32);
        let avail_w = (self.rect_w - GRID_PAD * 2.0 - self.margin_w.max(0.0) - self.scrollbar_w.max(0.0))
            .max(cell_w * MIN_COLS as f32);

        GridSize {
            cols: ((avail_w / cell_w).floor() as usize).clamp(MIN_COLS, MAX_COLS),
            rows: ((avail_h / cell_h).floor() as usize).clamp(MIN_ROWS, MAX_ROWS),
        }
    }


    /// 正文第一列的 x 起点（相对窗口）。与 `measure` 同源：调用点拿它摆 margin 与
    /// 正文，不再各自加一遍 `margin_w`。
    pub(super) fn body_x(self) -> f32 {
        self.margin_w.max(0.0) + GRID_PAD
    }

    /// 正文右缘 x（相对窗口）。滚动条在正文之右：这是「鼠标越过右缘就不算最后一列」
    /// 的守卫用的那把尺子，与 `measure` 同一次宽度扣减。
    pub(super) fn body_right(self) -> f32 {
        self.rect_w - self.scrollbar_w.max(0.0) - GRID_PAD
    }
}

/// 只算行数（不依赖边栏宽）。`overlay_h` 是覆盖层预留高度。
pub(super) fn rows_for(rect_h: f32, cell_h: f32, overlay_h: f32) -> usize {
    let cell_h = cell_h.max(MIN_CELL_H);
    let avail_h = (rect_h - GRID_PAD * 2.0 - overlay_h.max(0.0))
        .max(cell_h * MIN_ROWS as f32);
    ((avail_h / cell_h).floor() as usize).clamp(MIN_ROWS, MAX_ROWS)
}

/// 只算列数（依赖边栏宽与滚动条宽）。
pub(super) fn cols_for(rect_w: f32, cell_w: f32, margin_w: f32, scrollbar_w: f32) -> usize {
    let cell_w = cell_w.max(MIN_CELL_W);
    // 正文与滚动条之间留一格间隙：硬折续行的折返钩子画在正文**末列**右下
    // （`marks_paint::wrap_hook_strokes`，占末列 0.58–0.88），不预留的话末列
    // 紧贴滚动条左缘，钩子被轨道盖住（owner 截图实证）。原版正文右端也留空隙。
    let gutter = body_scrollbar_gutter(cell_w, scrollbar_w);
    let avail_w = (rect_w - GRID_PAD * 2.0 - margin_w.max(0.0) - scrollbar_w.max(0.0) - gutter)
        .max(cell_w * MIN_COLS as f32);
    ((avail_w / cell_w).floor() as usize).clamp(MIN_COLS, MAX_COLS)
}

/// 单元格宽度的下限（点）。与旧 `cell_w.max(4.0)` 同一值。
pub(super) const MIN_CELL_W: f32 = 4.0;
/// 单元格高度的下限（点）。与旧 `cell_h.max(8.0)` 同一值。
pub(super) const MIN_CELL_H: f32 = 8.0;
/// 最少几列。过去 UI 侧夹到 `2`、内核夹到 `8`：两套地板，UI 算 2 列、内核变成 8 列，
/// 「画的列宽」与「算给 PTY 的列宽」就从此分家。现在只有一个口径。
pub(super) const MIN_COLS: usize = 8;
/// 最少几行。同上：过去 UI 夹到 `2`、内核夹到 `2` 但 UI 又给了 `cell_h * 4` 的下限，
/// 两处各写一遍。
pub(super) const MIN_ROWS: usize = 2;
/// 右侧滚动条轨道宽（点）。与 `pane_scrollbar::SB_W` 同一份常量：轨道从正文
/// 列数里扣掉，**不盖住最后一列**。过去滚动条浮动叠加在正文之上，最右一列
/// 被轨道盖住但仍算进 `cols` 上报给 PTY——那一列的内容用户永远看不见。
pub(super) const SCROLLBAR_W: f32 = 15.0;

/// 正文与滚动条之间的间隙（点）。硬折续行的折返钩子画在正文**末列**右下，
/// 不留这条间隙末列会紧贴滚动条左缘、钩子被轨道盖住（owner 截图实证；原版
/// 正文右端也留空隙）。有滚动条时留一格宽，无滚动条（bin）时为零。
pub(super) fn body_scrollbar_gutter(cell_w: f32, scrollbar_w: f32) -> f32 {
    if scrollbar_w > 0.0 { cell_w.max(MIN_CELL_W) } else { 0.0 }
}

#[cfg(test)]
#[path = "grid_size_tests.rs"]
mod tests;
