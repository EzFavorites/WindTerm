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
//! 它。**从零重算**，不做任何增量修改：上一帧的余数绝不带进下一帧，所以
//! 连续拖窗口 / 换字体 / 跨屏 DPI 都不会累积漂移。
//!
//! # 三条硬约束（`#[cfg(test)]` 里逐条钉住）
//!
//! 1. 正文左缘 = 装订线右缘：`body.min.x == segments[Fold].right()`；
//! 2. 正文尺寸是 cell 的**整数倍**：`body.width == cols*cell_w`、
//!    `body.height == rows*cell_h`。余数像素只许留在正文之外（`padding`），
//!    否则「画了 78 列却上报 78 列 + 半格」，最后一列的字会压到软折段上；
//! 3. 滚动条紧贴**正文之后最后一个预留段**（软折段）的右缘、与正文顶对齐，
//!    轨道高到面板内容底：`scrollbar.left == soft.right`、`scrollbar.top == body.top`、
//!    `scrollbar.height == content_h ≥ body.height`（差不到一格）。软折段固定一格、
//!    锚在滚动条左侧——这一步刻意保持改造前的像素位置，钩子不随余数左右跳。
//!
//! # `clip`：区域重叠的最后一道闸
//!
//! resize 的中间态里，本帧几何（新尺寸）与内核快照（旧尺寸）不是同一次产物：
//! 快照可能多出若干行 / 若干列。`body` 保证几何自身自洽，`clip` 保证**任何**
//! 绘制都出不了本帧正文：它是 `body ∩ 面板内容区`，正常尺寸下逐像素等于
//! `body`，只有在面板窄到不足一格时才小于 `body`（那时宁可少画，也不许压到
//! 相邻控件上）。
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

/// 行尾折返箭头（↵）的像素几何。
///
/// 它画在软折段里，而那段只有 `cell_w` 宽。横向一律按 `cell_w` 算：早先按
/// `cell_h` 定横宽，在等宽字体（`cell_h > cell_w`）下箭头右半边会伸进紧邻的
/// 滚动条，被滑块压掉。纵向仍按 `cell_h`，箭头才不会被压扁。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WrapArrowGeom {
    /// 竖笔 x。
    pub x: f32,
    /// 横笔长度（向左收）。
    pub w: f32,
    pub top: f32,
    pub bot: f32,
}

pub(super) fn wrap_arrow_geom(soft_wrap_x: f32, cell: Vec2, y: f32) -> WrapArrowGeom {
    let w = (cell.x * 0.18).max(1.0);
    // 落在软折段的右半边（行尾），但整段仍留一圈气口给滚动条。
    let x = soft_wrap_x + (cell.x - w).max(0.0) * 0.72;
    let cy = y + cell.y * 0.5;
    let half = cell.y * 0.28;
    WrapArrowGeom { x, w, top: cy - half, bot: cy + half }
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
#[derive(Clone, Copy, Debug, PartialEq)]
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

/// 布局的全部输入。**所有变化源都改写成这个值**（窗口尺寸 / 字体度量 / DPI
/// 都已折叠进 `rect` 与 `cell_*`），因此「从零重算」只需重新构造一次。
#[derive(Clone, Copy, Debug)]
pub(super) struct LayoutInput {
    /// 面板矩形（逻辑点）。字体 / DPI 变化后由调用方给新的 `cell_*`。
    pub rect: egui::Rect,
    pub cell_w: f32,
    pub cell_h: f32,
    pub margin: MarginState,
    /// 最后一行绝对行号（只影响行号列宽）。
    pub last_line: i64,
    /// hex 视图没有边栏 / 软折 / 滚动条，正文直接铺到 `rect.max.x - GRID_PAD`。
    pub bin: bool,
}

/// 一帧的终端布局：六段 + 边栏几何 + 格子尺寸 + 行列数 + 正文矩形。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TerminalLayout {
    pub cell_w: f32,
    pub cell_h: f32,
    /// 正文列数（PTY 列数）。
    pub cols: usize,
    pub rows: usize,
    /// 面板内纵向内容顶（`rect.min.y + GRID_PAD`）。
    pub top: f32,
    /// 面板内容高（`rect.height() - GRID_PAD*2`）。滚动条轨道高度来源：
    /// 轨道跟**面板**等高（与改造前逐像素一致），正文跟**整数格**等高，
    /// 两者最多差不到一格（`padding.y`）。
    pub content_h: f32,
    /// 正文矩形（约束 1–2 的产物）：所有正文 / 标记 / 光标都以它为准。
    pub body: egui::Rect,
    /// 绘制裁剪区：`body ∩ 面板内容区`。正常尺寸下等于 `body`。
    pub clip: egui::Rect,
    /// 正文之外的余数像素（右 / 下），不塞字符。
    pub padding: Vec2,
    pub segments: [Segment; 6],
    pub margin: MarginGeom,
}

impl TerminalLayout {
    /// 唯一计算点：给定面板 rect + 格子尺寸 + 边栏开关 + 是否有历史，算出全部六段。
    ///
    /// 纯函数、从零重算、无缓存：同一份输入必然得到同一份布局（幂等性由
    /// `recompute_is_idempotent_*` 钉住）。
    pub(super) fn compute(input: LayoutInput) -> Self {
        let LayoutInput { rect, cell_w, cell_h, margin: m, last_line, bin } = input;
        // 1. 字体度量。低于 1px 的格子无法排版（调用方已按 4×8 兜底）。
        let cell_w = cell_w.max(1.0);
        let cell_h = cell_h.max(1.0);
        // 2. 装订线五列开关 → 边栏宽。
        let margin = margin_geometry(&m, cell_w, last_line);
        let gutter_right = rect.min.x + GRID_PAD + margin.content_width;
        let top = rect.min.y + GRID_PAD;

        // 3. 右侧两段的锚点。滚动条**常显**且贴窗口右缘（`PANEL_MARGIN_INSET`
        //    抵消 CentralPanel 的 frame margin）；软折段常驻一格，在正文之后。
        let sb_w = if bin { 0.0 } else { SB_W };
        let soft_w = if bin { 0.0 } else { cell_w };
        let sb_x = rect.max.x + PANEL_MARGIN_INSET - sb_w;
        // 4. 正文可用宽 / 高。bin 没有软折与滚动条，右界就是面板内容右缘——
        //    不能再借用 `sb_x`（它外扩了 INSET，会把正文顶出面板 6px）。
        //
        //    非 bin 时正文与软折段之间**固定留一格**（`GAP`）：软折钩子是
        //    一个符号，不是标点，紧贴最后一个字时看起来就像压住了它
        //    （窄窗下正文只有五列，`aaaaa]` 连成一串）。这一格从正文可用宽里
        //    扣，而不是把软折段右移——右移会撞上贴窗口右缘的滚动条。
        let soft_gap_w = if bin { 0.0 } else { GAP * cell_w };
        let right_limit = if bin {
            rect.max.x - GRID_PAD
        } else {
            sb_x - soft_w - soft_gap_w
        };
        let body_avail = (right_limit - gutter_right).max(0.0);
        let avail_h = (rect.height() - GRID_PAD * 2.0).max(0.0);
        // 5. 只收**装得下**的整数格。下限 1 是退化保护：面板窄于一格时仍要有
        //    一个合法网格，由 `clip` 负责不画出去。
        let cols = ((body_avail / cell_w).floor() as usize).clamp(1, MAX_COLS);
        let rows = ((avail_h / cell_h).floor() as usize).clamp(1, MAX_ROWS);
        // 6. 正文矩形 + 余数。约束 2：宽高必须是 cell 整数倍。
        let body = egui::Rect::from_min_size(
            egui::pos2(gutter_right, top),
            egui::vec2(cols as f32 * cell_w, rows as f32 * cell_h),
        );
        let padding = egui::vec2(
            (body_avail - body.width()).max(0.0),
            (avail_h - body.height()).max(0.0),
        );
        // 7. 裁剪区：正常等于 body；面板窄于 / 矮于一格（或窄到连边栏都放不下）
        //    时收紧到面板内，宁可这一帧一个字都不画，也不许压到相邻控件上。
        let clip_min = egui::pos2(
            body.min.x.clamp(rect.min.x, rect.max.x),
            body.min.y.clamp(rect.min.y, rect.max.y),
        );
        let clip_max = egui::pos2(
            body.max.x.min(right_limit).clamp(clip_min.x, rect.max.x),
            body.max.y.min(rect.max.y - GRID_PAD).clamp(clip_min.y, rect.max.y),
        );
        let clip = egui::Rect::from_min_max(clip_min, clip_max);

        // 8. 六段。前三段铺满「面板左缘 → 正文左缘」，正文之后依次是软折段与
        //    滚动条；`padding.x` 是最后的余数，落在软折段与滚动条之间。
        let seg0_x = rect.min.x + GRID_PAD;
        let seg0_w = ((if m.blank { PAD_L } else { 0.0 })
            + (if m.timestamp { STAMP_COLS + GAP } else { 0.0 }))
            * cell_w;
        let seg1_w = (if m.number {
            number_cols(last_line) as f32 + SYMBOL_GAP
        } else {
            0.0
        }) * cell_w;
        let body_seg = Segment { kind: SegmentKind::Body, x: body.min.x, width: body.width() };
        // 软折段锚在滚动条左侧一格，**紧贴滚动条**（约束 3 不变）。正文与它
        // 之间至少一格气口的保证来自上面 `right_limit` 里扣掉的那一格：正文
        // 的余数 `padding.x` 落在这条缝里，于是正文最后一列到箭头的最小距离
        // 恒为 `GAP`（余数为 0 时正好一格），宽窗下再多出余数本身。
        let soft_seg_w = soft_w;
        let soft_x = (sb_x - soft_seg_w).max(body.right());
        let segments = [
            Segment { kind: SegmentKind::Timestamp, x: seg0_x, width: seg0_w },
            Segment { kind: SegmentKind::LineNumber, x: seg0_x + seg0_w, width: seg1_w },
            Segment {
                kind: SegmentKind::Fold,
                x: seg0_x + seg0_w + seg1_w,
                width: (body.min.x - (seg0_x + seg0_w + seg1_w)).max(0.0),
            },
            body_seg,
            Segment { kind: SegmentKind::SoftWrap, x: soft_x, width: soft_seg_w },
            Segment { kind: SegmentKind::Scrollbar, x: sb_x, width: sb_w },
        ];

        Self {
            cell_w,
            cell_h,
            cols,
            rows,
            top,
            content_h: avail_h,
            body,
            clip,
            padding,
            segments,
            margin,
        }
    }

    /// 正文左上角（面板绝对坐标）。所有正文 / 标记 / 光标都以它为原点。
    pub(super) fn body_origin(&self) -> egui::Pos2 {
        self.body.min
    }

    /// 正文列数（`paint_rows` 用它夹住绘制范围，不许铺到软折段 / 滚动条）。
    pub(super) fn body_cols(&self) -> usize {
        self.cols
    }

    /// 软折段左缘：软折钩子 / 折返箭头画在这里，正好是正文右缘之后一格。
    pub(super) fn soft_wrap_x(&self) -> f32 {
        self.segments[4].x
    }

    /// 滚动条轨道矩形：贴窗口右缘、与正文顶对齐、高到面板内容底（约束 3）。
    pub(super) fn scrollbar_rect(&self) -> egui::Rect {
        let sb = self.segments[5];
        egui::Rect::from_min_size(
            egui::pos2(sb.x, self.body.min.y),
            egui::vec2(sb.width, self.content_h),
        )
    }

    /// 边栏内容宽（`MarginMetrics.width` 的唯一来源）。
    pub(super) fn margin_width(&self) -> f32 {
        self.margin.content_width
    }
}

#[cfg(test)]
mod tests {
    /// 行号列宽跟的是「最后一行**绝对行号**」的位数，不是回看深度的位数。
    ///
    /// 未封顶时 `base == 0`，两个口径数值相同，这个错法完全看不出来；
    /// scrollback 封顶之后 `base` 才推进，而 `history + rows` 会把行号算小。
    /// 真实后果只有一格宽度：列按偏少的位数排，六位数的行号被挤掉一位。
    /// 这条测试钉住「两种算法确实不同」，`pane.rs` 用哪个由代码审查保证。
    #[test]
    fn the_line_number_column_follows_the_scroll_base_not_the_history_depth() {
        // 封顶后的典型形态：历史停在上限（5 位），base 已经推进到 9 万。
        let history: i64 = 10_000;
        let base: i64 = 90_000;
        let rows: i64 = 40;
        let scroll_base = base + history;

        assert_eq!(number_cols(history + rows), 5, "只加 history：行号算成 5 位");
        assert_eq!(number_cols(scroll_base + rows), 6, "scroll_base：真行号是 6 位");
        assert!(
            number_cols(scroll_base + rows) > number_cols(history + rows),
            "封顶后按 history 排行号列会窄一格，长跑会话里六位数会被挤掉"
        );
    }

    use super::*;

    const CELL_W: f32 = 8.0;
    const CELL_H: f32 = 16.0;
    const PAD: f32 = GRID_PAD;

    fn rect_at(x: f32, y: f32, w: f32, h: f32) -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h))
    }

    fn layout(rect: egui::Rect, cw: f32, ch: f32, m: MarginState) -> TerminalLayout {
        TerminalLayout::compute(LayoutInput {
            rect,
            cell_w: cw,
            cell_h: ch,
            margin: m,
            last_line: 100,
            bin: false,
        })
    }

    fn default_layout() -> TerminalLayout {
        layout(rect_at(0.0, 0.0, 800.0, 420.0), CELL_W, CELL_H, MarginState::default())
    }

    fn assert_three_invariants(l: &TerminalLayout, what: &str) {
        // 1) 正文左缘 = 装订线右缘。
        assert!(
            (l.body.min.x - l.segments[2].right()).abs() < 0.01,
            "{what}: body.left {:.3} != gutter.right {:.3}",
            l.body.min.x,
            l.segments[2].right()
        );
        // 2) 正文尺寸为 cell 整数倍。
        assert!(
            (l.body.width() - l.cols as f32 * l.cell_w).abs() < 0.01
                && (l.body.height() - l.rows as f32 * l.cell_h).abs() < 0.01,
            "{what}: body {:?} 不是 {}x{} 的整数倍",
            l.body,
            l.cols,
            l.rows
        );
        // 3) 滚动条贴软折段右缘、与正文顶对齐、轨道高到面板底。
        let sb = l.scrollbar_rect();
        assert!(
            (sb.min.x - l.segments[4].right()).abs() < 0.01,
            "{what}: 滚动条左缘 {:.3} != 软折段右缘 {:.3}",
            sb.min.x,
            l.segments[4].right()
        );
        assert!(
            (sb.min.y - l.body.min.y).abs() < 0.01,
            "{what}: 滚动条没和正文顶对齐"
        );
        assert!(
            (sb.height() - l.content_h).abs() < 0.01,
            "{what}: 轨道高 {:.3} != 面板内容高 {:.3}",
            sb.height(),
            l.content_h
        );
        assert!(
            sb.height() >= l.body.height() - 0.01 && sb.height() < l.body.height() + l.cell_h,
            "{what}: 轨道高与正文高的差超过一格"
        );
        // 余数绝不进正文：padding 小于一格。
        assert!(
            l.padding.x < l.cell_w + 0.01 && l.padding.y < l.cell_h + 0.01,
            "{what}: 余数 {:.3} 超过一格",
            l.padding.x
        );
        // 4) 软折钩子与正文之间恒有一格气口：钩子不是标点，贴住最后一个字
        //    时窄窗下会连成 `aaaaa]` 一串。这一格从正文可用宽里扣，不靠余数。
        assert!(
            l.segments[4].x - l.body.right() >= GAP * l.cell_w - 0.01,
            "{what}: 软折钩子离正文 {:.3} < 一格 {:.3}",
            l.segments[4].x - l.body.right(),
            GAP * l.cell_w
        );
    }

    #[test]
    fn three_invariants_hold_across_window_sizes_fonts_and_margins() {
        // 只取「装得下边栏 + 至少一格」的面板：连边栏都放不下的退化尺寸由
        // `no_panel_size_can_clip_outside_itself` 负责（那里只要求不越界）。
        let rects = [
            rect_at(0.0, 0.0, 800.0, 420.0),
            rect_at(37.0, 53.0, 1534.0, 861.0),
            rect_at(-120.0, 10.0, 420.0, 180.0),
        ];
        let cells = [(8.0, 16.0), (7.3, 17.9), (12.0, 24.0)];
        let mut m = MarginState::default();
        for (i, (cw, ch)) in cells.iter().enumerate() {
            for r in rects {
                for combo in 0..32u32 {
                    m.blank = combo & 1 != 0;
                    m.number = combo & 2 != 0;
                    m.fold = combo & 4 != 0;
                    m.symbol = combo & 8 != 0;
                    m.timestamp = combo & 16 != 0;
                    let l = layout(r, *cw, *ch, m);
                    assert_three_invariants(&l, &format!("rect#{r:?} cell#{i} m{combo}"));
                }
            }
        }
    }

    #[test]
    fn no_panel_size_can_clip_outside_itself() {
        // 极端尺寸（比边栏窄、比一格矮）：三条约束可以退化，但**裁剪区绝不许
        // 越出面板**——这是「区域重叠」的底线。
        let mut m = MarginState::default();
        for (w, h) in [(40.0, 30.0), (96.0, 60.0), (160.0, 90.0), (2.0, 2.0)] {
            for combo in 0..32u32 {
                m.blank = combo & 1 != 0;
                m.number = combo & 2 != 0;
                m.fold = combo & 4 != 0;
                m.symbol = combo & 8 != 0;
                m.timestamp = combo & 16 != 0;
                let r = rect_at(11.0, 23.0, w, h);
                let l = layout(r, CELL_W, CELL_H, m);
                assert!(l.clip.width() >= 0.0 && l.clip.height() >= 0.0, "裁剪区反了");
                assert!(
                    l.clip.min.x >= r.min.x - 0.01
                        && l.clip.max.x <= r.max.x + 0.01
                        && l.clip.min.y >= r.min.y - 0.01
                        && l.clip.max.y <= r.max.y + 0.01,
                    "{w}x{h} m{combo}: 裁剪区 {:?} 越出面板 {r:?}",
                    l.clip
                );
            }
        }
    }

    #[test]
    fn body_starts_after_the_gutter_at_the_panel_origin() {
        let l = layout(rect_at(37.0, 53.0, 800.0, 420.0), CELL_W, CELL_H, MarginState::default());
        assert!((l.body_origin().x - (37.0 + PAD + l.margin_width())).abs() < 0.01);
        assert!((l.body_origin().y - (53.0 + PAD)).abs() < 0.01);
        assert!((l.body_origin().x - l.segments[3].x).abs() < 0.01);
    }

    #[test]
    fn gutter_segments_and_body_tile_contiguously() {
        let l = default_layout();
        // 边栏三段 + 正文左缘：这一段必须严丝合缝（正文左缘 = 装订线右缘）。
        for pair in l.segments.windows(2).take(3) {
            assert!(
                (pair[0].right() - pair[1].x).abs() < 0.01,
                "{:?} 右缘 {:.3} != {:?} 左缘 {:.3}",
                pair[0].kind,
                pair[0].right(),
                pair[1].kind,
                pair[1].x
            );
        }
        // 正文 → 软折段之间是 `padding.x` + 固定一格气口：后者是软折钩子与
        // 最后一个字之间的呼吸位，宽窗下再多出余数本身。
        let seam = l.padding.x + GAP * CELL_W;
        assert!(
            (l.segments[4].x - l.segments[3].right() - seam).abs() < 0.01,
            "正文与软折段之间 = 余数 + 一格气口"
        );
        assert!(
            l.segments[4].x - l.segments[3].right() >= GAP * CELL_W - 0.01,
            "无论窗口多窄，软折钩子都不许贴住正文最后一列"
        );
    }

    #[test]
    fn soft_wrap_marker_sits_right_after_the_last_column() {
        let l = default_layout();
        let body = l.segments[3];
        let soft = l.segments[4];
        // 软折段锚在滚动条左侧一格：与改造前的像素位置相同。
        assert!((soft.width - CELL_W).abs() < 0.01, "软折段常驻一格");
        assert!((soft.right() - l.segments[5].x).abs() < 0.01, "软折段紧贴滚动条");
        // 正文与软折段之间 = 固定一格气口 + 余数。
        assert!((soft.x - body.right() - l.padding.x - GAP * CELL_W).abs() < 0.01);
        assert!(l.padding.x >= 0.0 && l.padding.x < CELL_W);
        assert!(
            l.soft_wrap_x() - body.right() >= GAP * CELL_W - 0.01,
            "软折钩子至少离正文一格，否则窄窗下会看着像压住了最后一个字"
        );
    }

    #[test]
    fn wrap_arrow_stays_inside_its_one_cell_segment() {
        // 回归：箭头横向曾按 cell_h 定宽，等宽字体下 cell_h > cell_w，右半边
        // 伸进紧邻的滚动条被滑块压掉（用户截图实锤）。现在横宽只认 cell_w。
        for (cw, ch) in [(7.3, 17.9), (8.0, 16.0), (12.0, 24.0), (4.0, 20.0)] {
            let g = super::wrap_arrow_geom(700.0, egui::vec2(cw, ch), 100.0);
            assert!(g.x >= 700.0, "{cw}x{ch}: 箭头不能画进正文");
            assert!(
                g.x + g.w <= 700.0 + cw + 0.01,
                "{cw}x{ch}: 箭头右缘 {:.3} 越过软折段右缘 {}，会压滚动条",
                g.x + g.w,
                700.0 + cw
            );
            assert!((g.top - (100.0 + ch * 0.22)).abs() < 0.01);
            assert!((g.bot - (100.0 + ch * 0.78)).abs() < 0.01);
        }
    }

    #[test]
    fn scrollbar_right_edge_extends_past_the_panel_into_the_margin() {
        let l = default_layout();
        let sb = l.segments[5];
        assert_eq!(sb.kind, SegmentKind::Scrollbar);
        assert!((sb.right() - (800.0 + PANEL_MARGIN_INSET)).abs() < 0.01);
        assert!((sb.width - SB_W).abs() < 0.01);
    }

    #[test]
    fn scrollbar_is_always_present_regardless_of_history() {
        // 布局不读历史：滚动条常显，正文列数与轨道宽度都不随历史跳变。
        let a = layout(rect_at(0.0, 0.0, 800.0, 420.0), CELL_W, CELL_H, MarginState::default());
        let b = layout(rect_at(0.0, 0.0, 800.0, 420.0), CELL_W, CELL_H, MarginState::default());
        assert_eq!(a.segments[5].width, b.segments[5].width);
        assert_eq!(a.body_cols(), b.body_cols());
    }

    #[test]
    fn resize_keeps_fixed_segments_constant_and_stretches_only_the_body() {
        let m = MarginState::default();
        let wide = layout(rect_at(0.0, 0.0, 1200.0, 420.0), CELL_W, CELL_H, m);
        let narrow = layout(rect_at(0.0, 0.0, 600.0, 420.0), CELL_W, CELL_H, m);
        for i in [0usize, 1, 2, 4, 5] {
            assert_eq!(wide.segments[i].width, narrow.segments[i].width, "段 {i} 不该随窗宽变");
        }
        assert!(wide.body_cols() > narrow.body_cols());
    }

    #[test]
    fn recompute_is_idempotent_across_grow_and_shrink() {
        // 800 → 1200 → 800：余数不带进下一帧，回来必须逐字段相同。
        let m = MarginState::default();
        let a = layout(rect_at(0.0, 0.0, 800.0, 600.0), CELL_W, CELL_H, m);
        let _ = layout(rect_at(0.0, 0.0, 1200.0, 900.0), CELL_W, CELL_H, m);
        let b = layout(rect_at(0.0, 0.0, 800.0, 600.0), CELL_W, CELL_H, m);
        assert_eq!(a, b, "同输入必须同布局（无累积漂移）");
    }

    #[test]
    fn font_change_recomputes_and_returns_to_the_same_layout() {
        let m = MarginState::default();
        let r = rect_at(0.0, 0.0, 1000.0, 700.0);
        let a = layout(r, 8.0, 16.0, m);
        let _ = layout(r, 9.5, 20.0, m);
        let b = layout(r, 8.0, 16.0, m);
        assert_eq!(a, b);
        assert_ne!(a.cols, layout(r, 9.5, 20.0, m).cols);
    }

    #[test]
    fn tiny_panel_clips_instead_of_spilling_into_neighbours() {
        // 面板比一格还窄 / 还矮：正文矩形仍按一格算（网格必须合法），但裁剪区
        // 必须落在面板内 —— 这是「区域重叠」最后的闸门。
        let r = rect_at(10.0, 20.0, 40.0, 30.0);
        let l = layout(r, CELL_W, CELL_H, MarginState::default());
        assert!(l.clip.width() >= 0.0 && l.clip.height() >= 0.0);
        assert!(l.clip.min.x >= r.min.x && l.clip.max.x <= r.max.x + 0.01, "裁剪区越出面板");
        assert!(l.clip.min.y >= r.min.y && l.clip.max.y <= r.max.y + 0.01);
        assert!(l.body.width() >= l.clip.width() && l.body.height() >= l.clip.height());
    }

    #[test]
    fn clip_equals_the_body_for_normal_sizes() {
        let l = default_layout();
        assert_eq!(l.clip, l.body, "正常尺寸下裁剪区就是正文，不会少画一个像素");
    }

    #[test]
    fn padding_is_the_leftover_outside_the_body() {
        let l = default_layout();
        // 余数只许留在正文之外：正文右缘之后、软折段之前的那条缝。
        // 缝 = `padding.x` + 固定一格气口（钩子与字的呼吸位）。
        assert!(
            (l.segments[4].x - l.body.right() - l.padding.x - GAP * CELL_W).abs() < 0.01
        );
        assert!(l.padding.x >= 0.0 && l.padding.y >= 0.0);
        assert!(l.padding.x < CELL_W && l.padding.y < CELL_H);
    }

    #[test]
    fn bin_has_no_softwrap_or_scrollbar_and_stays_inside_the_panel() {
        let l = TerminalLayout::compute(LayoutInput {
            rect: rect_at(0.0, 0.0, 800.0, 420.0),
            cell_w: CELL_W,
            cell_h: CELL_H,
            margin: MarginState::default(),
            last_line: 100,
            bin: true,
        });
        assert_eq!(l.segments[4].width, 0.0, "bin 无软折段");
        assert_eq!(l.segments[5].width, 0.0, "bin 无滚动条");
        assert!(l.body.right() <= 800.0 - PAD + 0.01, "bin 正文不许铺出面板");
        assert!((l.segments[3].right() - l.body.right()).abs() < 0.01);
    }
}
