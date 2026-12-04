//! 终端纵向六段布局的**唯一权威**。
//!
//! 六段：时间戳 | 行号 | 折叠 | 正文 | 软换行 | 滚动条。
//!
//! # 为什么必须只有这一处计算
//!
//! 过去六段宽度分散在 margin / pane / pane_scrollbar / marks_paint / view 各自
//! 计算：正文从 `rect.min.x + GRID_PAD + margin.width` 起算、滚动条在
//! `rect.max.x - GRID_PAD - SB_W` 处浮动、软折钩子画在正文最后一列……任何一处
//! 改了宽度，其他处都不会跟着动，于是永远漂移、永远 off-by-N：
//!
//! - 滚动条浮动压在正文上（正文铺到滚动条下）；
//! - 软折钩子画在正文最后一列，被滚动条压住；
//! - 改边栏开关，正文起点与滚动条位置各自为政。
//!
//! 现在 `TerminalLayout::compute` 原子地算好六段的 `x + width`，所有渲染器只读
//! 它。不变式：
//!
//! - 六段连续无缝，前段右缘 = 后段左缘；
//! - 正文右缘 = 软折段左缘（钩子画软折段，不侵入正文）；
//! - 软折段右缘 = 滚动条段左缘；
//! - 滚动条段右缘 = `rect.max.x - GRID_PAD`（贴窗口右缘）。
//!
//! # 与设计稿的差异
//!
//! 设计稿的段清单是 6 段，但实际边栏有 4 列（时间戳 / 行号 / 折叠 / 符号）加
//! 左右留白。符号列（提示符 `›` / 硬折 `~`）排在折叠列之后、正文之前，这里把
//! 它和右边距一起并入「折叠」段（`Fold` 段的宽度 = 折叠列 + 符号列 + 右边距），
//! 于是六段仍连续无缝，而 `fold_center` / `sym_center` 单独暴露给边栏绘制。

use crate::ui::*;
use term_app::margin::MarginState;
use term_core::config::{MAX_COLS, MAX_ROWS};

/// 左边距（单元格）。`Margin Blank` 关掉时归零。
pub(super) const PAD_L: f32 = 0.5;
/// 右边距：边栏与正文之间的呼吸位。
pub(super) const PAD_R: f32 = 1.0;
/// `[HH:MM:SS]` 正好 10 个字符。
pub(super) const STAMP_COLS: f32 = 10.0;
/// 列与列之间的固定间隔。
pub(super) const GAP: f32 = 1.0;
/// 行号与符号之间的间隔（比 `GAP` 宽一档，见 margin.rs 原注释）。
pub(super) const SYMBOL_GAP: f32 = 2.0;
/// 符号列（`›` / `~`）占一格。
pub(super) const SYMBOL_COLS: f32 = 1.0;
/// 折叠标记列（`▸`）占一格。
pub(super) const FOLD_COLS: f32 = 1.0;
/// 行号列最窄 3 格：否则每进一位整列会跳。
pub(super) const MIN_NUMBER_COLS: usize = 3;
/// 行号列最宽 6 格（99 万行以后截断，不再把正文挤没）。
pub(super) const MAX_NUMBER_COLS: usize = 6;

/// 滚动条 / 轨道宽（兼容终端 GIF 观测约 15pt）。滚动条段、边栏药丸让位复用同一个值。
pub(super) const SB_W: f32 = 15.0;

/// 滑块右缘相对 `rect.max.x` 的外扩量：CentralPanel 右 margin 8px 减去原版
/// 滑块到窗口边线的 2px 间隙（原版图实测「还空 2 个」）= +6。滑块贴边但留 2px。
pub(super) const PANEL_MARGIN_INSET: f32 = 6.0;

/// 行号列宽度（格数）。沿用「3 格起、6 格封顶」的旧口径。
pub(super) fn number_cols(last_line: i64) -> usize {
    let n = last_line.max(0) as u64 + 1;
    n.to_string().len().clamp(MIN_NUMBER_COLS, MAX_NUMBER_COLS)
}

/// 六段的身份。数组顺序就是从左到右的物理顺序。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SegmentKind {
    Timestamp,
    LineNumber,
    Fold,
    Body,
    SoftWrap,
    Scrollbar,
}

/// 一段：起点 + 宽度，单位是面板像素（含 `GRID_PAD`）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Segment {
    pub kind: SegmentKind,
    pub x: f32,
    pub width: f32,
}

impl Segment {
    pub(super) fn right(&self) -> f32 {
        self.x + self.width
    }
}

/// 边栏内部几何（相对 `rect.min.x`，**已含** `GRID_PAD`）。
///
/// `content_width` 不含 `GRID_PAD`：它是边栏自身占多宽，`MarginMetrics.width` 读它，
/// 原有的「宽度 = 单元格数」单测口径保持不变。
#[derive(Clone, Copy, Debug)]
pub(super) struct MarginGeom {
    pub content_width: f32,
    pub stamp_x: f32,
    pub num_right: f32,
    pub fold_center: f32,
    pub fold_on: bool,
    pub sym_center: f32,
}

/// 唯一一处计算边栏各列的 x。`margin.rs` 只读结果，不再自己算。
pub(super) fn margin_geometry(m: &MarginState, cell_w: f32, last_line: i64) -> MarginGeom {
    let mut x = GRID_PAD;
    if m.blank {
        x += PAD_L * cell_w;
    }
    let stamp_x = x;
    if m.timestamp {
        x += (STAMP_COLS + GAP) * cell_w;
    }
    let digits = if m.number { number_cols(last_line) } else { 0 };
    let num_right = x + digits as f32 * cell_w;
    if m.number {
        x += digits as f32 * cell_w + SYMBOL_GAP * cell_w;
    }
    let fold_center = x + FOLD_COLS * cell_w * 0.5;
    if m.fold {
        x += (FOLD_COLS + GAP) * cell_w;
    }
    let sym_center = x + SYMBOL_COLS * cell_w * 0.5;
    if m.symbol {
        x += SYMBOL_COLS * cell_w;
    }
    if m.blank {
        x += PAD_R * cell_w;
    }
    MarginGeom {
        content_width: x - GRID_PAD,
        stamp_x,
        num_right,
        fold_center,
        fold_on: m.fold,
        sym_center,
    }
}

/// 一帧的终端布局：六段 + 边栏几何 + 格子尺寸 + 行列数。
#[derive(Clone, Copy)]
pub(super) struct TerminalLayout {
    pub cell_w: f32,
    pub cell_h: f32,
    /// 正文列数（PTY 列数）。
    pub cols: usize,
    pub rows: usize,
    /// 面板内纵向内容顶（`rect.min.y + GRID_PAD`）。
    pub top: f32,
    /// 内容高（`rect.height() - GRID_PAD*2`），滚动条轨道高度来源。
    pub content_h: f32,
    pub segments: [Segment; 6],
    pub margin: MarginGeom,
}

impl TerminalLayout {
    /// 唯一计算点：给定面板 rect + 格子尺寸 + 边栏开关 + 是否有历史，算出全部六段。
    ///
    /// `bin`：hex 视图没有边栏、软换行、滚动条，正文直接铺到 `rect.max.x - GRID_PAD`。
    pub(super) fn compute(
        rect: egui::Rect,
        cell_w: f32,
        cell_h: f32,
        m: &MarginState,
        last_line: i64,
        has_history: bool,
        bin: bool,
    ) -> Self {
        let avail_h = (rect.height() - GRID_PAD * 2.0).max(cell_h * 4.0);
        let rows = ((avail_h / cell_h) as usize).clamp(2, MAX_ROWS);
        let margin = margin_geometry(m, cell_w, last_line);

        let body_x = rect.min.x + GRID_PAD + margin.content_width;
        // 软换行 / 滚动条只在 Text 模式占位；bin 下两者都为 0，正文铺满。
        let soft_w = if bin { 0.0 } else { cell_w };
        // 滚动条**常显**（原版口径）：不管有没有历史都占位，避免无历史时正文列数
        // 跳变、滚动条忽隐忽现。bin 模式无滚动条段（正文铺满）。
        let sb_w = if bin { 0.0 } else { SB_W };
        // 滚动条**贴 term 显示区右边线**：`rect` 是 CentralPanel 内容区，它的右缘
        // 距窗口右边线还有 egui 默认 frame margin（实测 8px）。原版滑块距边线
        // 2-3px，所以把滑块右缘外扩到 `rect.max.x + MARGIN_INSET`（贴边线）。
        // 左缘同理内收——`rect.min.x` 左侧也是同宽 margin。
        let sb_x = rect.max.x + PANEL_MARGIN_INSET - sb_w;
        let soft_x = sb_x - soft_w;
        let body_avail = (soft_x - body_x).max(0.0);
        let cols = ((body_avail / cell_w) as usize).clamp(2, MAX_COLS);
        let body_w = body_avail.max(0.0);

        let seg0_x = rect.min.x + GRID_PAD;
        let seg0_w = ((if m.blank { PAD_L } else { 0.0 })
            + (if m.timestamp { STAMP_COLS + GAP } else { 0.0 }))
            * cell_w;
        let seg1_x = seg0_x + seg0_w;
        let seg1_w = (if m.number {
            number_cols(last_line) as f32 + SYMBOL_GAP
        } else {
            0.0
        }) * cell_w;
        let seg2_x = seg1_x + seg1_w;
        let seg2_w = (body_x - seg2_x).max(0.0);

        let segments = [
            Segment { kind: SegmentKind::Timestamp, x: seg0_x, width: seg0_w },
            Segment { kind: SegmentKind::LineNumber, x: seg1_x, width: seg1_w },
            Segment { kind: SegmentKind::Fold, x: seg2_x, width: seg2_w },
            Segment { kind: SegmentKind::Body, x: body_x, width: body_w },
            Segment { kind: SegmentKind::SoftWrap, x: soft_x, width: soft_w },
            Segment { kind: SegmentKind::Scrollbar, x: sb_x, width: sb_w },
        ];

        Self {
            cell_w,
            cell_h,
            cols,
            rows,
            top: rect.min.y + GRID_PAD,
            content_h: (rect.height() - GRID_PAD * 2.0).max(0.0),
            segments,
            margin,
        }
    }

    /// 正文左上角（面板绝对坐标）。所有正文 / 标记 / 光标都以它为原点。
    pub(super) fn body_origin(&self) -> egui::Pos2 {
        egui::pos2(self.segments[3].x, self.top)
    }

    /// 正文列数（`paint_rows` 用它夹住绘制范围，不许铺到软折段 / 滚动条）。
    pub(super) fn body_cols(&self) -> usize {
        self.cols
    }

    /// 软折段左缘：软折钩子 / 折返箭头画在这里，正好是正文右缘之后一格。
    pub(super) fn soft_wrap_x(&self) -> f32 {
        self.segments[4].x
    }

    /// 滚动条轨道矩形：贴窗口右缘，占满内容高。
    pub(super) fn scrollbar_rect(&self) -> egui::Rect {
        let sb = self.segments[5];
        egui::Rect::from_min_size(
            egui::pos2(sb.x, self.top),
            egui::vec2(sb.width, self.content_h),
        )
    }

    /// 边栏内容宽（`MarginMetrics.width` 的唯一来源）。
    pub(super) fn margin_width(&self) -> f32 {
        self.margin.content_width
    }

    /// 平移一份布局（预览窗把同一套六段搬进框里）。
    pub(super) fn translate(&self, dx: f32, dy: f32) -> TerminalLayout {
        let shift = |s: &Segment| Segment { x: s.x + dx, ..*s };
        TerminalLayout {
            top: self.top + dy,
            segments: self.segments.map(|s| shift(&s)),
            margin: MarginGeom {
                stamp_x: self.margin.stamp_x + dx,
                num_right: self.margin.num_right + dx,
                fold_center: self.margin.fold_center + dx,
                sym_center: self.margin.sym_center + dx,
                ..self.margin
            },
            ..*self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: f32 = 8.0;
    const PAD: f32 = GRID_PAD;
    const WIN_W: f32 = 800.0;

    fn rect() -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(WIN_W, 420.0))
    }

    fn layout(m: &MarginState, has_history: bool) -> TerminalLayout {
        TerminalLayout::compute(rect(), CELL, 16.0, m, 100, has_history, false)
    }

    #[test]
    fn six_segments_tile_contiguously() {
        let m = MarginState::default();
        let l = layout(&m, true);
        for pair in l.segments.windows(2) {
            assert!(
                (pair[0].right() - pair[1].x).abs() < 0.01,
                "{:?} 右缘 {:.3} != {:?} 左缘 {:.3}",
                pair[0].kind,
                pair[0].right(),
                pair[1].kind,
                pair[1].x
            );
        }
    }

    #[test]
    fn scrollbar_right_edge_extends_past_the_panel_into_the_margin() {
        let l = layout(&MarginState::default(), true);
        let sb = l.segments[5];
        assert_eq!(sb.kind, SegmentKind::Scrollbar);
        // `rect` 是 CentralPanel 内容区，右缘距窗口边线还有 PANEL_MARGIN_INSET(8px)。
        // 滑块右缘外扩这段 margin，贴 term 显示区右边线（原版距边线 2-3px）。
        assert!(
            (sb.right() - (WIN_W + PANEL_MARGIN_INSET)).abs() < 0.01,
            "滚动条右缘必须外扩 8px 贴窗口边线"
        );
        assert!((sb.width - SB_W).abs() < 0.01);
    }

    #[test]
    fn soft_wrap_sits_between_body_and_scrollbar() {
        let l = layout(&MarginState::default(), true);
        let body = l.segments[3];
        let soft = l.segments[4];
        let sb = l.segments[5];
        assert!((body.right() - soft.x).abs() < 0.01, "正文右缘 = 软折段左缘");
        assert!((soft.right() - sb.x).abs() < 0.01, "软折段右缘 = 滚动条段左缘");
        assert!((soft.width - CELL).abs() < 0.01, "软折段常驻一格");
        // 软折钩子的 x 就在正文右缘之后一格。
        assert!((l.soft_wrap_x() - body.right()).abs() < 0.01);
    }

    #[test]
    fn scrollbar_is_always_present_regardless_of_history() {
        let m = MarginState::default();
        let with = layout(&m, true);
        let without = layout(&m, false);
        // 滚动条**常显**（原版口径）：有无历史段宽都是 SB_W，不跳变。
        assert_eq!(without.segments[5].width, with.segments[5].width, "滚动条常显");
        assert_eq!(without.body_cols(), with.body_cols(), "正文列数不随历史跳变");
        // 滚动条段右缘贴窗口右缘。
        let sb = without.segments[5];
        assert!((sb.right() - (WIN_W + PANEL_MARGIN_INSET)).abs() < 0.01);
    }

    #[test]
    fn margin_owns_the_body_origin() {
        let l = layout(&MarginState::default(), true);
        // 正文起点 = GRID_PAD + 边栏内容宽。
        assert!((l.segments[3].x - (PAD + l.margin_width())).abs() < 0.01);
        assert!((l.body_origin().x - l.segments[3].x).abs() < 0.01);
        assert_eq!(l.body_origin().y, PAD);
    }

    #[test]
    fn consecutive_segments_before_body_are_contiguous_too() {
        let m = MarginState::default();
        let l = layout(&m, true);
        // 折叠段（含符号列 + 右边距）的右缘必须正好是正文起点。
        assert!((l.segments[2].right() - l.segments[3].x).abs() < 0.01);
    }

    #[test]
    fn resize_keeps_fixed_segments_constant_and_stretches_only_the_body() {
        let m = MarginState::default();
        let wide = TerminalLayout::compute(
            egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1200.0, 420.0)),
            CELL, 16.0, &m, 100, true, false,
        );
        let narrow = TerminalLayout::compute(
            egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(600.0, 420.0)),
            CELL, 16.0, &m, 100, true, false,
        );
        // 时间戳 / 行号 / 折叠 / 软换行 / 滚动条宽度恒定，只有正文伸缩。
        for i in [0usize, 1, 2, 4, 5] {
            assert_eq!(wide.segments[i].width, narrow.segments[i].width, "段 {i} 不该随窗宽变");
        }
        assert!(wide.body_cols() > narrow.body_cols());
    }

    #[test]
    fn bin_has_no_softwrap_or_scrollbar() {
        let l = TerminalLayout::compute(rect(), CELL, 16.0, &MarginState::default(), 100, true, true);
        assert_eq!(l.segments[4].width, 0.0, "bin 无软折段");
        assert_eq!(l.segments[5].width, 0.0, "bin 无滚动条");
        assert!((l.segments[3].right() - l.segments[5].x).abs() < 0.01);
    }

    #[test]
    fn translate_moves_every_segment_uniformly() {
        let l = layout(&MarginState::default(), true);
        let t = l.translate(30.0, 5.0);
        for (a, b) in l.segments.iter().zip(t.segments.iter()) {
            assert!((b.x - (a.x + 30.0)).abs() < 0.01);
            assert_eq!(a.width, b.width);
        }
    }
}
