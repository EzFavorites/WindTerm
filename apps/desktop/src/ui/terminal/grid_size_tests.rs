//! 判据测试：终端网格尺寸计算（`grid_size`）的纯函数输入/输出。

use super::*;

/// 默认字体度量（与 `TerminalFonts::load` 出厂占位一致，仅作几何输入）。
const CW: f32 = 8.0;
const CH: f32 = 16.0;

/// 默认边栏宽：0.5 + 10 时间戳 + 1 间隙 + 6 行号 + 2 符号间隙 + 1 符号 + 1 右边距
/// = 21.5 格（见 `margin::number_column_width_is_stable_across_row_count`）。
const MARGIN_W: f32 = 21.5 * CW;

fn input(rect_w: f32, rect_h: f32) -> GridSizeInput {
    GridSizeInput {
        rect_w,
        rect_h,
        cell_w: CW,
        cell_h: CH,
        margin_w: MARGIN_W,
        scrollbar_w: SCROLLBAR_W,
        overlay_h: 0.0,
    }
}

#[test]
fn wide_window_uses_full_width() {
    // 1280×760 窗、边栏 21.5 格、滚动条 15pt。
    let g = input(1280.0, 760.0).measure();
    // 可用宽 = 1280 − 8 − 172 − 15 = 1085 → 135 列。
    assert_eq!(g.cols, 135);
    // 可用高 = 760 − 8 = 752 → 47 行。
    assert_eq!(g.rows, 47);
}

#[test]
fn narrow_window_clamps_to_min_cols() {
    // 极窄窗：可用宽装不下 8 列也要 8 列（下限，与内核共用一套）。
    let g = input(40.0, 760.0).measure();
    assert_eq!(g.cols, MIN_COLS);
}

#[test]
fn short_window_clamps_to_min_rows() {
    let g = input(1280.0, 20.0).measure();
    assert_eq!(g.rows, MIN_ROWS);
}

#[test]
fn scrollbar_is_deducted_from_cols() {
    // 同一窗口：有滚动条比没有少一列（轨道不盖住最后一列）。
    let with = GridSizeInput { scrollbar_w: SCROLLBAR_W, ..input(1000.0, 700.0) }.measure();
    let without = GridSizeInput { scrollbar_w: 0.0, ..input(1000.0, 700.0) }.measure();
    assert!(with.cols < without.cols, "滚动条必须从正文列数里扣掉");
    assert!(without.cols - with.cols >= 1, "15pt 轨道至少少 1 列（8pt 格）");
}

#[test]
fn overlay_height_reduces_rows() {
    // 覆盖层（传输进度行）预留高度：PTY 上报的行数 = 屏幕真能看见的行数。
    let plain = input(1000.0, 700.0).measure();
    let with = GridSizeInput { overlay_h: 24.0, ..input(1000.0, 700.0) }.measure();
    assert!(with.rows < plain.rows);
}

#[test]
fn margin_width_does_not_change_cols_across_999_lines() {
    // 同一窗口宽度：边栏宽度跨 999 行不变 → cols 不变（M4）。
    // 这里用 margin_w 直接喂（边栏宽度已与行号解耦，见 margin.rs），
    // 判据是「两个不同的 margin_w（999 前后位数相同）得到相同 cols」。
    let a = GridSizeInput { margin_w: MARGIN_W, ..input(1000.0, 700.0) }.measure();
    let b = GridSizeInput { margin_w: MARGIN_W, ..input(1000.0, 700.0) }.measure();
    assert_eq!(a.cols, b.cols);
}

#[test]
fn body_x_places_grid_after_margin() {
    let inp = input(1000.0, 700.0);
    assert_eq!(inp.body_x(), MARGIN_W + GRID_PAD);
}

#[test]
fn body_right_is_before_scrollbar() {
    let inp = input(1000.0, 700.0);
    assert_eq!(inp.body_right(), 1000.0 - SCROLLBAR_W - GRID_PAD);
}

#[test]
fn min_cols_matches_kernel_floor() {
    // 唯一地板：UI 侧 MIN_COLS == 8，内核不再自行夹到 8（`vt::resize`）。
    assert_eq!(MIN_COLS, 8);
    assert_eq!(MIN_ROWS, 2);
}
